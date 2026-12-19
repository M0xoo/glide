//! How long correcting one utterance takes, with and without learned words:
//! `cargo run --release -p glide-core --example vocab_bench`.
use glide_core::learn::{Learned, Pair};
use glide_core::vocab::{correct, Vocab};

fn main() {
    let apps: Vec<String> = (0..120).map(|i| format!("App Number {i}")).collect();
    let labels: Vec<String> = (0..200).map(|i| format!("Label {i} here")).collect();
    let heard = vec!["Open the quarterly report and send it to Moe calls please".to_string(), "Open the quarterly report and send it to Mo calls please".to_string()];
    for n in [0usize, 50, 500] {
        let pairs = (0..n).map(|i| Pair { heard: format!("heard word{i}"), meant: format!("Meant{i}"), count: 1, last_ms: 1 }).collect();
        let l = Learned { pairs };
        let t = std::time::Instant::now();
        let mut v = Vocab::for_glide(&apps, &labels);
        v.add_learned(l.as_pairs());
        let build = t.elapsed();
        let t = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(correct(&heard, &v));
        }
        println!("{n:4} learned: build {build:?}, correct {:?}", t.elapsed() / 20);
    }
}
