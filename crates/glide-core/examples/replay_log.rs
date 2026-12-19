//! Run recorded utterances through today's correction with a list of apps and print what it
//! changes: `cargo run -p glide-core --example replay_log -- <heard.tsv> <apps.txt> [heard-names.tsv]` (one
//! utterance per line, its readings tab-separated, best first; one app name per line).
use glide_core::vocab::{correct, Vocab};
use std::collections::HashSet;
use std::sync::OnceLock;

fn in_word_list(w: &str) -> bool {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS
        .get_or_init(|| std::fs::read_to_string("/usr/share/dict/words").map(|t| t.lines().map(str::to_lowercase).collect()).unwrap_or_default())
        .contains(w)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let heard = std::fs::read_to_string(&args[1]).unwrap();
    let apps: Vec<String> = std::fs::read_to_string(&args[2]).unwrap().lines().map(str::to_string).collect();
    let mut v = Vocab::for_glide(&apps, &[]);
    v.with_words(in_word_list);
    // The names heard ahead of time, as Glide uses them (`heard-names.tsv`), when given.
    if let Some(path) = args.get(3) {
        let text = std::fs::read_to_string(path).unwrap();
        v.add_learned(text.lines().filter_map(|l| {
            let mut f = l.split('\t');
            let (meant, heard, anywhere) = (f.next()?, f.next()?, f.next()?);
            Some((heard.to_string(), meant.to_string(), anywhere == "1"))
        }));
    }
    let (mut n, mut changed) = (0, 0);
    for line in heard.lines() {
        let readings: Vec<String> = line.split('\t').map(str::to_string).collect();
        n += 1;
        let got = correct(&readings, &v).text;
        if got != readings[0] {
            changed += 1;
            println!("{:?} -> {got:?}", readings[0]);
        }
    }
    println!("{changed}/{n} changed");
}
