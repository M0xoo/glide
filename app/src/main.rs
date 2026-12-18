use rune::{AppSpec, Cx, El, col, text};
#[derive(Default)] struct S;
fn view(_: &S, _: &mut Cx<S>) -> El { col().child(text("glide")) }
fn main() { rune::run(AppSpec::new("Glide", (300.0, 200.0), S::default, view)); }
