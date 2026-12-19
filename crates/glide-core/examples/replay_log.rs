//! Run recorded utterances through today's correction with a list of apps and print what it
//! changes: `cargo run -p glide-core --example replay_log -- <heard.tsv> <apps.txt>` (one
//! utterance per line, its readings tab-separated, best first; one app name per line).
use glide_core::vocab::{correct, Vocab};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let heard = std::fs::read_to_string(&args[1]).unwrap();
    let apps: Vec<String> = std::fs::read_to_string(&args[2]).unwrap().lines().map(str::to_string).collect();
    let v = Vocab::for_glide(&apps, &[]);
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
