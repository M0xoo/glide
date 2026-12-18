//! Print what Glide sees in the frontmost window: `cargo run -p glide-desktop --example observe [query]`.

#[cfg(target_os = "macos")]
fn main() {
    use glide_desktop::{format, macos::MacDesktop, Desktop, ObserveOptions};
    let desk = MacDesktop::new();
    println!("{:?}", desk.permissions());
    let opts = ObserveOptions { query: std::env::args().nth(1), ..Default::default() };
    let started = std::time::Instant::now();
    match desk.observe(&opts) {
        Ok(o) => println!("{}took {:?}", format::observation(&o), started.elapsed()),
        Err(e) => eprintln!("observe failed: {e}"),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
