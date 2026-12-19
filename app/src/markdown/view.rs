//! Draws a parsed answer with Rune: rich text for each block, links open in the browser.

use super::{parse, Block, Inline, Style};
use crate::theme::{self, font};
use rune::{col, el, rich, row, text, Link, LinkPaint, Span, El, TextStyle};

/// `md` as a column of blocks, `key` keeping element keys unique.
pub fn view<S: 'static>(key: &str, md: &str) -> El {
    blocks::<S>(key, &parse(md))
}

fn blocks<S: 'static>(key: &str, bs: &[Block]) -> El {
    col().key(key.to_string()).w_full().gap(8.0).children(bs.iter().enumerate().map(|(i, b)| block::<S>(&format!("{key}.{i}"), b)))
}

fn block<S: 'static>(key: &str, b: &Block) -> El {
    match b {
        Block::Para(i) => inline::<S>(key, i, font::BODY),
        Block::Heading(level, i) => inline::<S>(key, i, if *level <= 2 { font::HEADING } else { font::SUBHEADING }),
        Block::List { start, items } => col().key(key.to_string()).w_full().gap(4.0).children(items.iter().enumerate().map(|(n, item)| {
            let marker = match start {
                Some(first) => format!("{}.", first + n as u64),
                None => "•".to_string(),
            };
            row()
                .w_full()
                .gap(7.0)
                .items_start()
                .child(text(marker).font(font::BODY).color(theme::text_dim()).min_w(12.0))
                .child(col().grow(1.0).shrink().min_w(0.0).child(blocks::<S>(&format!("{key}.{n}"), item)))
        })),
        Block::Code(code) => col()
            .key(key.to_string())
            .w_full()
            .px(10.0)
            .py(8.0)
            .radius(8.0)
            .fill(theme::BLACK.alpha(0.35))
            .border(1.0, theme::hairline())
            .child(text(code.clone()).font(font::CODE).color(theme::text()).wrap()),
        Block::Quote(inner) => row()
            .key(key.to_string())
            .w_full()
            .gap(9.0)
            .child(el().w(2.0).h_full().radius(1.0).fill(theme::accent().alpha(0.6)))
            .child(col().grow(1.0).shrink().min_w(0.0).child(blocks::<S>(&format!("{key}.q"), inner))),
        Block::Rule => el().key(key.to_string()).w_full().h(1.0).fill(theme::hairline()),
    }
}

fn inline<S: 'static>(key: &str, i: &Inline, style: TextStyle) -> El {
    let mut spans: Vec<Span> = i
        .styles
        .iter()
        .map(|(r, s)| {
            let span = Span::new(r.start, r.end);
            match s {
                Style::Bold => span.weight(650.0),
                Style::Italic => span.italic(),
                Style::Strike => span.color(theme::text_dim()),
                Style::Code => span.mono().bg(theme::INK.alpha(0.1), 2.0),
            }
        })
        .collect();
    spans.extend(i.links.iter().map(|(r, _)| Span::new(r.start, r.end).color(theme::accent()).underline(theme::accent().alpha(0.5))));
    let mut t = rich(i.text.clone(), spans).key(key.to_string()).font(style).color(theme::text()).w_full().selectable(true);
    for (r, url) in &i.links {
        t = t.link(Link::new(r.clone(), url.clone()).href(url.clone()).hover(LinkPaint::new().underline(theme::accent())));
    }
    if !i.links.is_empty() {
        t = t.on_link(|_: &mut S, url: &str, _| open(url));
    }
    t
}

/// Open a link in the default browser (web links only).
fn open(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}
