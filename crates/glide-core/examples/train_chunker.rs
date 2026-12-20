//! Trains the voice chunker (`glide_core::chunk`) and scores it.
//!
//!   cargo run --release -p glide-core --example train_chunker              train, write model.tsv, score
//!   cargo run --release -p glide-core --example train_chunker -- score     score the built-in model
//!   … -- score my-labelled.txt                                             on a file of your own
//!
//! The training set is made here from phrasings and fillings, with the recognizer's habits
//! (missing or stray punctuation, lowercase, cut-off partials) put in. `chunker/test.txt` was
//! written apart from it and is never trained on.

use glide_core::chunk::{head_start, kind_features, start_features, words, Kind, Model};
use std::collections::HashMap;
use std::fmt::Write;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

const APP: &[&str] = &[
    "Chrome", "Google Chrome", "Safari", "Notes", "the Notes app", "Mail", "Slack", "Spotify", "Finder", "the Finder", "TextEdit", "Calculator", "the calculator", "Terminal",
    "my terminal", "Wisp", "Messages", "WhatsApp", "Figma", "Photoshop", "Photo Booth", "Music", "Calendar", "my calendar", "Reminders", "System Settings", "settings",
    "Xcode", "VS Code", "Cursor", "Zoom", "Teams", "Word", "Excel", "PowerPoint", "Keynote", "Pages", "Numbers", "Preview", "Maps", "Notion", "Obsidian", "Discord",
    "Telegram", "Firefox", "Arc", "Linear", "Find My", "FaceTime", "Photos", "Podcasts", "the App Store", "Activity Monitor", "Docker", "cmux", "Glide",
];
const SITE: &[&str] = &[
    "YouTube", "Gmail", "my Gmail", "gmail.com", "Twitter", "X", "x.com", "Facebook", "Reddit", "GitHub", "my GitHub", "chess.com", "Google", "google.com", "Amazon", "LinkedIn",
    "Netflix", "Wikipedia", "Hacker News", "Product Hunt", "Stack Overflow", "Google Maps", "Google Drive", "Google Docs", "Instagram", "flashscore", "the New York Times",
    "the BBC website", "Airbnb", "Booking", "booking.com", "Skyscanner", "ChatGPT", "Claude", "gemini.google.com", "my bank's website", "the company website", "Trello", "Jira", "Vercel",
];
const PLACE: &[&str] = &[
    "home", "the home page", "my profile", "my inbox", "the inbox", "settings", "the settings page", "the downloads folder", "downloads", "my documents", "the desktop", "my desktop",
    "the first tab", "the second tab", "the last tab", "the Gmail tab", "the other tab", "the next page", "the previous page", "page two", "the pricing page", "the background work task",
    "the first task", "the Claude Code voice task", "promotions", "social", "notifications", "my messages", "the pull requests", "the issues tab", "my repositories", "the checkout",
    "the trash", "the applications folder", "the project folder", "the login page", "bookmarks", "history", "the top of the page", "the bottom", "the comments", "the reviews section",
    "trending", "my library", "the archive", "the sent folder", "drafts", "the billing section", "the Find and Replace page", "the docs", "the next slide", "the search page",
];
const NAME: &[&str] = &["Sarah", "Alex", "Mark", "my mom", "John", "the team", "Maria", "Tom", "my boss", "Ahmed", "David and Lucy", "him", "her", "them", "everyone", "Mokhles", "Priya", "the client"];
const THING: &[&str] = &[
    "the first post", "this tab", "the preview", "the link", "that file", "the second email", "the last message", "this window", "the video", "the red button", "the login button",
    "the note", "the report", "the screenshots", "this paragraph", "the title", "the Gmail tab and the Figma tab", "all the open tabs", "the old drafts", "the invoice", "the photo",
    "the first two rows", "everything on the desktop", "the post", "the search bar", "the play button", "this repo", "the top result", "the images and the videos", "the box", "the reply",
    "it", "this", "that one", "them", "both of them", "all of them", "the second one",
];
const TOPIC: &[&str] = &[
    "flights to Lisbon", "cheap hotels in Porto", "the weather tomorrow", "how to open and close files in Python", "the best pizza near me", "how to write and send a newsletter",
    "a classification model that runs locally", "Tottenham versus Arsenal", "running shoes", "how to go from junior to senior", "rock and roll playlists", "search and rescue dogs",
    "jobs in Berlin", "how to make and sell candles", "AI news", "how to delete and restore a branch", "standing desks under three hundred dollars", "the population of Peru",
    "play and learn toys", "what time the game starts", "Rust async tutorials", "a recipe for carbonara", "the new MacBook", "how to find and replace in Word", "salt and pepper shakers",
    "click and collect stores", "noise cancelling headphones", "train tickets to Paris", "the meaning of serendipity", "how to start and grow a podcast", "copy and paste shortcuts",
];
const SAID: &[&str] = &[
    "I'll be late", "the meeting is moved to Friday", "thanks for the help", "I'll open the office and close it later", "we can go and check it tomorrow", "please send the file and call me",
    "go home and get some sleep", "I will look at it tonight", "buy milk and eggs", "I'm going to open the door and wait for you", "the build is green", "let's go to the park then play tennis",
    "happy birthday", "I love it", "can you check the numbers and reply by noon", "it is working perfectly now", "hello world", "the new version is much better and faster",
    "open the link and click accept", "don't forget to close the window", "see you at five", "yes that works for me", "I finished the report and sent it to Mark", "we should talk about the budget",
    "you can use Glide and write whatever you want", "check it now", "nice work", "try it and tell me what you think", "I want to add a new provider", "stop by and say hi",
    "take the train then walk", "show up early and find a seat", "first we open the app then we search for a song", "clean the kitchen", "call the dentist and book a visit", "start at nine and finish at five",
];

fn go(r: &mut Rng) -> String {
    let (app, site, place) = (r.of(APP), r.of(SITE), r.of(PLACE));
    match r.below(30) {
        0..=5 => format!("open {app}"),
        6..=7 => format!("open {site}"),
        8..=10 => format!("go to {site}"),
        11..=13 => format!("go to {place}"),
        14 => format!("{} {app}", r.of(&["launch", "start", "switch to", "go to", "go back to", "bring up", "open up", "show me", "fire up", "jump to", "get me to", "pull up"])),
        15 => format!("{} {place}", r.of(&["open", "go back to", "switch to", "show me", "take me to", "head to", "head over to", "scroll to", "navigate to", "return to", "jump to"])),
        16 => format!("{} {site}", r.of(&["pull up", "bring up", "go back to", "head to", "take me to", "visit", "go on", "hop over to", "navigate to", "load", "go over to"])),
        17 => r.of(&["open a new tab", "open a new window", "open a new tab in Chrome", "open a private window", "open another tab"]).into(),
        18 => r.of(&["scroll down", "scroll up", "go back", "go home", "go forward", "scroll down a bit", "scroll to the bottom", "go back one page", "scroll back up", "next page", "go up"]).into(),
        19 => format!("{} {app} and {}", r.of(&["open", "launch", "open up"]), r.of(APP)),
        20 => format!("open {app} {}", r.of(&["for me", "again", "on my second screen", "in full screen", "real quick", "please"])),
        21 => format!("go to {site} in {}", r.of(&["Chrome", "Safari", "a new tab", "Firefox", "the same tab", "another window"])),
        22 => format!("{} {app}", r.of(&["can you open", "could you open", "I want you to open", "let's open", "I need you to go to", "would you launch", "let's go to", "can you go to", "try opening"])),
        23 => format!("go to {} {}", r.of(&["the", "my"]), r.of(&["reviewer task", "voice settings", "shared folder", "design file", "team page", "dashboard", "analytics tab", "photos folder", "account page", "project board"])),
        24 => format!("open {}", r.of(&["the menu", "the sidebar", "the downloads folder", "my documents", "the first post", "the second email", "the latest message", "the last file", "the project folder", "the top result", "the settings", "history", "the link in this post"])),
        25 => format!("go to {site} {}", r.of(&["dot com", "website", "page", "again", "for me"])),
        26 => format!("go to the {} app", app.trim_start_matches("the ").trim_end_matches(" app")),
        27 => format!("open the {} {}", r.of(&["Claude Code voice", "background work", "budget", "reviewer", "marketing", "pull request"]), r.of(&["task", "page", "folder", "tab", "document", "spreadsheet"])),
        28 => format!("switch back to {app}"),
        _ => format!("go {}", r.of(&["back to the home page", "to the next tab", "to the previous tab", "to my profile page", "back to my terminal", "to the top", "back to Wisp"])),
    }
}

fn act(r: &mut Rng) -> String {
    let (thing, topic, name, place, app) = (r.of(THING), r.of(TOPIC), r.of(NAME), r.of(PLACE), r.of(APP));
    match r.below(47) {
        0..=4 => format!("{} {topic}", r.of(&["search for", "look up", "find", "find me", "google", "search", "look for", "check", "do a search for"])),
        5..=7 => format!("{} {thing}", r.of(&["click on", "click", "press", "select", "tap on", "hit", "pick", "choose"])),
        8..=10 => format!("{} {thing}", r.of(&["close", "delete", "remove", "copy", "move", "rename", "archive", "hide", "mute", "reload", "download", "print", "share", "save", "star", "mark", "quit", "clear"])),
        11 => format!("close {app}"),
        12..=13 => format!("{} {thing}", r.of(&["summarize", "explain", "translate", "read", "read me", "check", "play", "highlight", "fix", "correct", "describe", "review", "pin", "like", "post"])),
        14 => format!("tell me {}", r.of(&["what it says", "what's new", "the latest message", "what the task is waiting for", "what you see", "how many there are", "who won", "if there is anything from Alex", "the price", "which one is cheaper", "what big game is on tomorrow"])),
        15 => r.of(&["what's on my calendar today", "what does it say", "what is the message from Alex", "how many emails do I have", "what are you doing", "is the build done", "what's this", "what time is it in Tokyo", "who sent it", "why is it waiting", "when is my next meeting"]).into(),
        16 => format!("play {}", r.of(&["the first video", "some jazz", "my liked songs", "Bohemian Rhapsody", "the latest episode", "it", "a song by Adele", "search and destroy", "it from the beginning"])),
        17 => format!("create {}", r.of(&["a new note", "a new folder", "a new task", "a folder called invoices", "an event for Friday at three", "a new document", "a spreadsheet", "a playlist for running", "a reminder for tomorrow", "a new post"])),
        18 => format!("{} {thing} {}", r.of(&["move", "drag", "copy", "put", "save", "send", "add"]), r.of(&["to the desktop", "into the project folder", "to the trash", "in a note", "to Sarah", "to the left side", "into one folder", "on my other screen", "inside notes", "to the cart"])),
        19 => r.of(&["turn on dark mode", "turn the volume down", "take a screenshot", "make it full screen", "undo that", "pause the music", "stop the video", "mute this tab", "lock the screen", "turn off the wifi", "empty the trash", "start a new problem", "run the tests", "select all", "save it", "send it", "post it", "submit", "press enter", "paste it", "do it again", "make it bold", "refresh the page", "log in", "sign me out", "skip the intro"]).into(),
        20 => format!("find {} {}", r.of(&["the top five", "the latest", "the cheapest", "three", "all the", "the best"]), r.of(&["posts about AI", "flights", "hotels with a pool", "emails from my bank", "repos about agents", "videos on cooking", "screenshots from today", "reviews"])),
        21 => format!("show me {}", r.of(&["the cheapest ones", "the latest posts", "what changed", "my top repositories", "the photos from last week", "how it works", "the results", "the unread ones"])),
        22 => format!("check {}", r.of(&["if there is anything new", "my chat history", "the weather", "who replied", "why it's waiting", "the first one", "whether it's done", "my notifications", "for updates"])),
        23 => format!("compare {}", r.of(&["the prices", "these two", "the first and the second", "both plans", "them"])),
        24 => format!("add {}", r.of(&["a window seat", "milk and eggs to the list", "it to my cart", "a title", "two more rows", "him to the group", "a comment", "it to favourites"])),
        25 => format!("sort {}", r.of(&["them by date", "by price", "the list by name", "the files by size"])),
        26 => format!("book {}", r.of(&["the cheapest one", "a table for two", "a window seat", "the first flight", "it for Friday"])),
        27 => format!("can you {}", r.of(&["summarize it", "fix the title", "close all the tabs", "find my keys note", "check my mail", "read it to me", "delete the first one"])),
        28 => format!("{} everything from {}", r.of(&["delete", "download", "copy", "move", "export"]), place),
        29 => format!("ask {name} for {}", r.of(&["the link", "an update", "the invoice", "a photo"])),
        30 => format!("call {name}"),
        31 => format!("keep {}", r.of(&["scrolling", "only the screenshots", "the first one", "looking", "one"])),
        32 => format!("set {}", r.of(&["a timer for ten minutes", "the volume to fifty", "the title to draft", "an alarm for seven", "it as default"])),
        33 => format!("{} it", r.of(&["read", "play", "post", "send", "close", "delete", "explain", "open", "copy", "rename", "download", "summarize", "accept", "merge"])),
        34 => format!("fill in {}", r.of(&["the form", "my address", "the email and the password", "the first field"])),
        35 => format!("change {}", r.of(&["the font", "the theme to dark", "my password", "the date to Tuesday", "the size and the color", "it to blue"])),
        36 => format!("scroll down until {}", r.of(&["you find the comments", "you see the price", "the end", "it stops"])),
        37 => format!("click {}", r.of(&["done", "on done", "accept", "sign in", "the send button", "next", "on search", "on the open button", "on go", "play", "on the third one", "compose", "on read my notes", "on log in", "on show more posts", "on create account", "on add to cart", "on the post button", "on view all", "on run and replay"])),
        38 => format!("group {}", r.of(&["them by project", "the files into one folder", "the screenshots"])),
        39 => format!("open {thing} and {}", r.of(&["the other one", "the one below it", "the one after that"])),
        40 => format!("get {}", r.of(&["the link", "the address", "me the phone number", "the URL", "a quote", "the first three results"])),
        41 => format!("answer {}", r.of(&["the first question", "it", "the call", "her email"])),
        42 => format!("try to {} {thing}", r.of(&["list", "open", "find", "close", "read", "play", "fix"])),
        43 => format!("help me {} {thing}", r.of(&["find", "write", "fix", "choose", "sort"])),
        44 => format!("let me {}", r.of(&["see it", "know when it's done", "read it", "know"])),
        45 => format!("write {}", r.of(&["numbers from one to ten", "a poem about the sea", "a summary", "a short reply", "an email to the landlord", "a post about it"])),
        _ => format!("{} the {} and the {}", r.of(&["close", "delete", "select", "compare", "share", "move"]), r.of(&["first", "red one", "Gmail tab", "top post", "old file"]), r.of(&["second", "blue one", "Figma tab", "one below", "new file"])),
    }
}

fn say(r: &mut Rng) -> String {
    // What's written can itself sound like orders ("open the link and click accept").
    let part = |r: &mut Rng| match r.below(10) {
        0..=5 => r.of(SAID).to_string(),
        6 => go(r),
        7..=8 => act(r),
        _ => other(r),
    };
    let mut said = part(r);
    for _ in 0..r.below(4) {
        let (join, next) = (r.of(&[" and", ".", ",", " then", " and then", " but", "", " because", " if", " so", " even though"]), part(r));
        let _ = write!(said, "{join} {next}");
    }
    let name = r.of(NAME);
    let lead = match r.below(20) {
        0..=1 => "type".into(),
        2..=3 => "write".into(),
        4..=5 => format!("tell {name}"),
        6 => format!("tell {name} that"),
        7 => format!("reply to {name} saying"),
        8 => "reply saying".into(),
        9 => format!("reply to {name} and say"),
        10 => format!("send {name} a message saying"),
        11 => format!("email {name} that"),
        12 => format!("text {name}"),
        13 => "create a new post saying".into(),
        14 => "write a note that says".into(),
        15 => format!("message {name} and tell {}", r.of(&["him", "her", "them"])),
        16 => "say".into(),
        17 => "reply".into(),
        18 => r.of(&["post a comment saying", "write back", "add a note saying", "type in", "leave a reply that says", "answer with", "draft an email saying", "write down"]).into(),
        _ => format!("remind me that {}", r.of(&["", "tomorrow", "tonight"])),
    };
    format!("{lead}{} {said}", r.of(&["", "", "", ":", ","]))
}

fn other(r: &mut Rng) -> String {
    let (app, thing, site) = (r.of(APP), r.of(THING), r.of(SITE));
    match r.below(14) {
        0..=3 => r.of(&["okay", "yeah", "yes", "no", "good job", "cool", "well", "hello", "hey", "alright", "perfect", "great", "right", "thanks", "um", "never mind", "exactly", "nope", "oh", "ah", "sure", "wait", "hold on", "no no no", "good", "nice", "listen to me", "please focus", "sorry", "actually", "you know what"]).into(),
        4 => format!("don't {}", r.of(&["open a new tab", "post it", "send it", "delete it", "close it", "reply", "go there", "open Safari", "click that", "touch it", "save it yet"])),
        5 => format!("no, {}", r.of(&["not that one", "the other one", "I mean the first one", "the second", "Tuesday", "that's wrong", "Chrome", "the blue one", "not there"])),
        6 => format!("when {}", r.of(&["you open it", "it loads", "you're done", "it finishes", "the page is ready", "he answers", "you get there", "the video ends"])),
        7 => format!("if {}", r.of(&["it's not there", "it is open", "he says yes", "you can't find it", "there are none", "possible"])),
        8 => r.of(&["I don't know", "I was stuck", "it is on my desktop", "this is my repo", "that's not what I said", "I didn't see it", "there is a new tab already", "I see it", "you are not good at this", "it is mine", "I mean the app", "I said the second one", "there are two of them", "that's it", "what I want is", "the one on the left", "you opened a new one", "there is a lot of screenshots", "it says it needs your approval", "I can't see it"]).into(),
        9 => format!("{} {}", r.of(&["open", "go to", "close", "click on", "search for", "type", "go back to"]), r.of(&["the", "a", "my", "that", "uh", "um the", "the um"])),
        10 => format!("no not {app}"),
        11 => format!("after {}", r.of(&["that", "it opens", "you finish", "you close it"])),
        12 => format!("once {}", r.of(&["it's open", "you're there", "that's done", "it loads"])),
        _ => format!("the {} {}", r.of(&["one about", "thing with", "page from"]), if r.chance(0.5) { thing } else { site }),
    }
}

type Labelled = Vec<(Kind, String)>;

/// What people hang on a thing they name: it has verbs, and is no action of its own.
fn detail(r: &mut Rng) -> &'static str {
    r.of(&[
        " where there are many games", " that I was watching", " you took", " I was on yesterday", ", the one about money", " which is on my desktop", " so I can read it", " because it's wrong",
        " if it's there", ", it is on this computer", " that I opened", " you just opened", ", just opened", " I had", " we talked about", " like the first one", " where you write things", ", the second one",
        " with the open tabs", " that says sign in", " called search and play", " named open this first", " I sent to Mark", " so I don't forget about it", " that is waiting", " and everything in it",
        " that has the most likes", " where it says download", ", whatever his name is", " or whatever", ", the one you closed", " you see there", " to see what's new", " to check the price",
        " that Mark wants to open", " that you can play", " who wrote it", " and why it's waiting", " as soon as you can", " that he asked me to read", " before I go", " it needs", ", you know the one",
        " that can run locally", " like the one I use", " that start at noon", " and the one below", ", it's the blue one", " I want to finish", " that I need to send",
    ])
}

fn piece(r: &mut Rng, kind: Kind) -> String {
    let mut text = plain_piece(r, kind);
    if matches!(kind, Kind::Go | Kind::Do) && r.chance(0.2) {
        text.push_str(detail(r));
    }
    text
}

fn plain_piece(r: &mut Rng, kind: Kind) -> String {
    match kind {
        Kind::Go => go(r),
        Kind::Do => act(r),
        Kind::Say => say(r),
        Kind::Other => other(r),
    }
}

fn utterance(r: &mut Rng) -> Labelled {
    let mut out: Labelled = Vec::new();
    if r.chance(0.18) {
        out.push((Kind::Other, other(r)));
    }
    let n = [1, 1, 1, 2, 2, 2, 2, 3, 3, 4][r.below(10)];
    for i in 0..n {
        let kind = match r.below(100) {
            x if x < if i == 0 { 48 } else { 22 } => Kind::Go,
            x if x < 78 => Kind::Do,
            x if x < 92 => Kind::Say,
            _ => Kind::Other,
        };
        let mut text = piece(r, kind);
        let filler = r.chance(0.12);
        if filler && kind != Kind::Other {
            text = format!("{} {text}", r.of(&["please", "hey Glide", "okay", "just", "can you", "now", "um", "uh", "okay now", "could you please", "go ahead and", "I want you to"]));
        }
        if !out.is_empty() && kind != Kind::Other && r.chance(0.72) {
            text = format!("{} {text}", r.of(&["and", "and", "and", "and", "then", "and then", "and then", "then", "after that", "also", "and also", "next", "and please", "but first", "so", "now", "and now", "once it's open", "plus"]));
        }
        let said = kind == Kind::Say;
        out.push((kind, text));
        // Words to write run to the end of what's said: nothing in them marks where they stop.
        if said {
            break;
        }
    }
    out
}

/// As the recognizer writes it: punctuation sometimes missing, sometimes where none was said.
fn heard(r: &mut Rng, u: Labelled) -> Labelled {
    let plain = r.chance(0.38);
    let last = u.len() - 1;
    let mut out = Vec::new();
    for (i, (kind, text)) in u.into_iter().enumerate() {
        let mut words: Vec<String> = text.split_whitespace().map(String::from).collect();
        if plain {
            words.iter_mut().for_each(|w| *w = w.trim_end_matches([',', '.', ':']).to_lowercase());
        } else {
            for w in words.iter_mut().rev().skip(1) {
                if r.chance(0.03) && !w.ends_with([',', '.', ':']) {
                    w.push(if r.chance(0.7) { ',' } else { '.' });
                }
            }
            if let Some(w) = words.last_mut() {
                if !w.ends_with([',', '.']) {
                    match r.below(10) {
                        0..=3 if i < last => w.push(','),
                        4..=5 if i < last => w.push('.'),
                        _ if i == last && r.chance(0.7) => w.push('.'),
                        _ => {}
                    }
                }
            }
        }
        out.push((kind, words.join(" ")));
    }
    // Still being said: everything after some word isn't there yet.
    if r.chance(0.4) {
        let total: usize = out.iter().map(|(_, t)| t.split_whitespace().count()).sum();
        let mut keep = 1 + r.below(total);
        let mut cut = Vec::new();
        for (kind, text) in out {
            if keep == 0 {
                break;
            }
            let part: Vec<&str> = text.split_whitespace().take(keep).collect();
            keep -= part.len();
            cut.push((kind, part.join(" ")));
        }
        out = cut;
    }
    out
}

struct Example {
    features: Vec<u32>,
    label: usize,
}

#[derive(Default)]
struct Index {
    ids: HashMap<String, u32>,
    seen: Vec<u32>,
}
impl Index {
    fn ids(&mut self, features: Vec<String>) -> Vec<u32> {
        features
            .into_iter()
            .map(|f| {
                let next = self.ids.len() as u32;
                let id = *self.ids.entry(f).or_insert(next);
                if id == next && self.seen.len() as u32 == next {
                    self.seen.push(0);
                }
                self.seen[id as usize] += 1;
                id
            })
            .collect()
    }
}

/// Softmax regression by AdaGrad with a little L2; `classes` = 2 for yes/no.
fn train(examples: &[Example], n: usize, classes: usize, r: &mut Rng) -> Vec<f32> {
    let (mut w, mut g2) = (vec![0.0f32; n * classes], vec![1e-6f32; n * classes]);
    let mut order: Vec<usize> = (0..examples.len()).collect();
    for epoch in 0..8 {
        for i in (1..order.len()).rev() {
            order.swap(i, r.below(i + 1));
        }
        let mut loss = 0.0;
        for &i in &order {
            let e = &examples[i];
            let mut z = vec![0.0f32; classes];
            for &f in &e.features {
                for (c, z) in z.iter_mut().enumerate() {
                    *z += w[f as usize * classes + c];
                }
            }
            let top = z.iter().copied().fold(f32::MIN, f32::max);
            let sum: f32 = z.iter().map(|z| (z - top).exp()).sum();
            let p: Vec<f32> = z.iter().map(|z| (z - top).exp() / sum).collect();
            loss -= p[e.label].max(1e-9).ln();
            for &f in &e.features {
                for (c, p) in p.iter().enumerate() {
                    let k = f as usize * classes + c;
                    let g = p - f32::from(u8::from(c == e.label)) + 2e-5 * w[k];
                    g2[k] += g * g;
                    w[k] -= 0.12 * g / g2[k].sqrt();
                }
            }
        }
        eprintln!("  epoch {epoch}: loss {:.4}", loss / examples.len() as f32);
    }
    w
}

fn fit() -> String {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut si, mut ki) = (Index::default(), Index::default());
    let (mut starts, mut kinds) = (Vec::new(), Vec::new());
    for _ in 0..60_000 {
        let u = utterance(&mut r);
        let u = heard(&mut r, u);
        let text = u.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" ");
        let w = words(&text);
        let mut from = 0;
        for (kind, t) in &u {
            let to = from + words(t).len();
            if from > 0 {
                // The gap before this piece, seen from the piece before it.
                let prev = starts_of(&u, from);
                starts.push(Example { features: si.ids(start_features(&w, prev, from)), label: 1 });
            }
            for i in from + 1..to {
                starts.push(Example { features: si.ids(start_features(&w, from, i)), label: 0 });
            }
            if to > from {
                kinds.push(Example { features: ki.ids(kind_features(&w, from, to)), label: Kind::ALL.iter().position(|k| k == kind).unwrap() });
            }
            from = to;
        }
    }
    eprintln!("{} gaps, {} pieces; {} + {} features", starts.len(), kinds.len(), si.ids.len(), ki.ids.len());
    let sw = train(&starts, si.ids.len(), 2, &mut r);
    let kw = train(&kinds, ki.ids.len(), 4, &mut r);
    let mut out = Vec::new();
    for (name, &id) in &si.ids {
        let v = sw[id as usize * 2 + 1] - sw[id as usize * 2];
        if v.abs() >= 0.12 && si.seen[id as usize] > 5 {
            out.push(format!("S\t{name}\t{v:.1}"));
        }
    }
    for (name, &id) in &ki.ids {
        let v = &kw[id as usize * 4..id as usize * 4 + 4];
        if v.iter().any(|v| v.abs() >= 0.12) && ki.seen[id as usize] > 5 {
            out.push(format!("K\t{name}\t{:.1}\t{:.1}\t{:.1}\t{:.1}", v[0], v[1], v[2], v[3]));
        }
    }
    out.sort();
    out.join("\n") + "\n"
}

/// Where the piece before the one starting at word `at` starts.
fn starts_of(u: &Labelled, at: usize) -> usize {
    let (mut from, mut prev) = (0, 0);
    for (_, t) in u {
        if from == at {
            return prev;
        }
        prev = from;
        from += words(t).len();
    }
    prev
}

fn labelled(path: &str) -> Vec<Labelled> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            l.split(" | ")
                .map(|p| {
                    let (k, t) = p.trim().split_at(2);
                    let kind = match k {
                        "g:" => Kind::Go,
                        "d:" => Kind::Do,
                        "s:" => Kind::Say,
                        "o:" => Kind::Other,
                        _ => panic!("no kind: {l}"),
                    };
                    (kind, t.trim().to_string())
                })
                .collect()
        })
        .collect()
}

/// Scores `m`, and (with the built-in model) what Glide would start before the user is done.
fn score(m: &Model, path: &str, show: bool) {
    let set = labelled(path);
    let (mut hit, mut extra, mut missed, mut whole, mut kinds, mut kinds_ok) = (0, 0, 0, 0, 0, 0);
    let (mut right, mut wrong, mut could) = (0, 0, 0);
    for u in &set {
        let text = u.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" ");
        let mut gold = Vec::new();
        let mut at = 0;
        for (k, t) in u {
            gold.push((at, *k));
            at += words(t).len();
        }
        let got = m.chunks(&text);
        let cuts: Vec<usize> = got.iter().skip(1).map(|c| c.start).collect();
        let want: Vec<usize> = gold.iter().skip(1).map(|g| g.0).collect();
        hit += cuts.iter().filter(|c| want.contains(c)).count();
        extra += cuts.iter().filter(|c| !want.contains(c)).count();
        missed += want.iter().filter(|c| !cuts.contains(c)).count();
        if cuts == want {
            whole += 1;
        }
        for c in &got {
            if let Some((_, k)) = gold.iter().find(|g| g.0 == c.start) {
                kinds += 1;
                kinds_ok += usize::from(*k == c.kind);
            }
        }
        if show && cuts != want {
            println!("  ✗ {}", got.iter().map(|c| format!("{:?}:{}", c.kind, c.text)).collect::<Vec<_>>().join(" | "));
        }
        // Word by word, as the partials come: the first head start Glide would take.
        let all: Vec<&str> = text.split_whitespace().collect();
        let chat = usize::from(gold.len() > 1 && gold[0].1 == Kind::Other);
        let (go, next) = (gold[chat], gold.get(chat + 1));
        if go.1 == Kind::Go && next.is_some_and(|n| n.1 != Kind::Other) {
            could += 1;
        }
        if let Some(c) = (1..=all.len()).find_map(|n| head_start(&all[..n].join(" "))) {
            let ok = go.1 == Kind::Go && c.start == go.0 && next.map(|g| g.0) == Some(c.start + c.words);
            if ok { right += 1 } else { wrong += 1 }
            if !ok {
                println!("  ! started “{}” of “{text}”", c.text);
            }
        }
    }
    let pct = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    println!("{path}: {} utterances", set.len());
    println!("  cuts: precision {:.1}%, recall {:.1}%; cut exactly right {:.1}%", pct(hit, hit + extra), pct(hit, hit + missed), pct(whole, set.len()));
    println!("  kind of piece: {:.1}% right", pct(kinds_ok, kinds));
    println!("  head starts (built-in model): {right} right, {wrong} wrong, of {could} possible");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let here = concat!(env!("CARGO_MANIFEST_DIR"), "/chunker");
    let built_in = || Model::parse(&std::fs::read_to_string(format!("{here}/model.tsv")).unwrap());
    if args.first().map(String::as_str) != Some("score") {
        let t = fit();
        std::fs::write(format!("{here}/model.tsv"), &t).unwrap();
        println!("model.tsv: {} weights, {} KB (rebuild to use it)", t.lines().count(), t.len() / 1024);
        return;
    }
    let show = args.iter().any(|a| a == "-v");
    let paths: Vec<String> = args[1..].iter().filter(|a| *a != "-v").cloned().collect();
    for p in if paths.is_empty() { vec![format!("{here}/test.txt")] } else { paths } {
        score(&built_in(), &p, show);
    }
}
