//! Glide's answers as Markdown: parsed (with `pulldown-cmark`) into a small document of blocks
//! of styled text, then drawn with Rune's rich text ([`view`]). Covers what an answer needs:
//! paragraphs, headings, bullet and numbered lists (nested), code (inline and blocks), quotes,
//! rules, bold, italic, strikethrough and links. Tables and images become plain text.

mod view;

pub use view::view;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Inline),
    Heading(u8, Inline),
    /// `start`: the first number of a numbered list; `None` for bullets.
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Code(String),
    Quote(Vec<Block>),
    Rule,
}

/// A run of text with styled byte ranges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Code,
}

impl Inline {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

pub fn parse(md: &str) -> Vec<Block> {
    let mut b = Builder::default();
    for ev in Parser::new_ext(md, Options::ENABLE_STRIKETHROUGH) {
        b.event(ev);
    }
    b.finish()
}

/// A container being filled: the document, a list item, or a quote.
#[derive(Default)]
struct Frame {
    blocks: Vec<Block>,
    /// Text not yet closed into a block (a tight list item's text has no paragraph).
    open: Option<Inline>,
}

#[derive(Default)]
struct Builder {
    frames: Vec<Frame>,
    /// Lists being built: their start number and finished items.
    lists: Vec<(Option<u64>, Vec<Vec<Block>>)>,
    /// Open inline styles and links: where they began in the open text.
    marks: Vec<(usize, Mark)>,
    code: Option<String>,
}

enum Mark {
    Style(Style),
    Link(String),
}

impl Builder {
    fn frame(&mut self) -> &mut Frame {
        if self.frames.is_empty() {
            self.frames.push(Frame::default());
        }
        self.frames.last_mut().expect("a frame")
    }

    fn inline(&mut self) -> &mut Inline {
        self.frame().open.get_or_insert_with(Inline::default)
    }

    fn push_text(&mut self, t: &str) {
        self.inline().text.push_str(t);
    }

    /// Close the open text as a paragraph (if there is any).
    fn flush(&mut self) {
        let f = self.frame();
        if let Some(i) = f.open.take().filter(|i| !i.is_empty()) {
            f.blocks.push(Block::Para(i));
        }
    }

    fn push_block(&mut self, b: Block) {
        self.flush();
        self.frame().blocks.push(b);
    }

    fn event(&mut self, ev: Event<'_>) {
        if let Some(code) = &mut self.code {
            match ev {
                Event::Text(t) => code.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let code = self.code.take().unwrap_or_default();
                    self.push_block(Block::Code(code.trim_end_matches('\n').to_string()));
                }
                _ => {}
            }
            return;
        }
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            Event::Text(t) => self.push_text(&t),
            Event::Code(t) => {
                let start = self.inline().text.len();
                self.push_text(&t);
                let end = self.inline().text.len();
                self.inline().styles.push((start..end, Style::Code));
            }
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.push_text("\n"),
            Event::Rule => self.push_block(Block::Rule),
            Event::Html(t) | Event::InlineHtml(t) => self.push_text(&t),
            Event::TaskListMarker(done) => self.push_text(if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        let at = self.inline().text.len();
        match tag {
            Tag::Paragraph | Tag::Heading { .. } => self.flush(),
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.frames.push(Frame::default());
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push((start, Vec::new()));
            }
            Tag::Item => self.frames.push(Frame::default()),
            Tag::Strong => self.marks.push((at, Mark::Style(Style::Bold))),
            Tag::Emphasis => self.marks.push((at, Mark::Style(Style::Italic))),
            Tag::Strikethrough => self.marks.push((at, Mark::Style(Style::Strike))),
            Tag::Link { dest_url, .. } => self.marks.push((at, Mark::Link(dest_url.to_string()))),
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(level) => {
                let text = self.frame().open.take().unwrap_or_default();
                if !text.is_empty() {
                    self.frame().blocks.push(Block::Heading(heading_level(level), text));
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                let inner = self.frames.pop().unwrap_or_default().blocks;
                self.push_block(Block::Quote(inner));
            }
            TagEnd::Item => {
                self.flush();
                let item = self.frames.pop().unwrap_or_default().blocks;
                if let Some((_, items)) = self.lists.last_mut() {
                    items.push(item);
                }
            }
            TagEnd::List(_) => {
                if let Some((start, items)) = self.lists.pop() {
                    self.push_block(Block::List { start, items });
                }
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link => {
                let Some((start, mark)) = self.marks.pop() else { return };
                let end = self.inline().text.len();
                if start < end {
                    let i = self.inline();
                    match mark {
                        Mark::Style(s) => i.styles.push((start..end, s)),
                        Mark::Link(url) => i.links.push((start..end, url)),
                    }
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.flush();
        while self.frames.len() > 1 {
            let inner = self.frames.pop().unwrap_or_default().blocks;
            self.frame().blocks.extend(inner);
        }
        self.frames.pop().unwrap_or_default().blocks
    }
}

fn heading_level(l: HeadingLevel) -> u8 {
    match l {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(blocks: &[Block]) -> &Inline {
        match &blocks[0] {
            Block::Para(i) => i,
            other => panic!("not a paragraph: {other:?}"),
        }
    }

    #[test]
    fn inline_styles_and_links_cover_their_words() {
        let b = parse("The total is **€1,240**, see `Q1.numbers` or [the sheet](https://x.dev/s).");
        let p = para(&b);
        assert_eq!(p.text, "The total is €1,240, see Q1.numbers or the sheet.");
        let at = |s: Style| p.styles.iter().find(|(_, x)| *x == s).map(|(r, _)| &p.text[r.clone()]);
        assert_eq!(at(Style::Bold), Some("€1,240"));
        assert_eq!(at(Style::Code), Some("Q1.numbers"));
        assert_eq!(p.links, vec![(p.text.find("the sheet").unwrap()..p.text.len() - 1, "https://x.dev/s".to_string())]);
    }

    #[test]
    fn lists_nest_and_keep_their_numbers() {
        let b = parse("Found 2:\n\n3. **Hotel A**: €120\n   - breakfast\n4. Hotel B: €98\n");
        assert!(matches!(&b[0], Block::Para(i) if i.text == "Found 2:"));
        let Block::List { start, items } = &b[1] else { panic!("{b:?}") };
        assert_eq!(*start, Some(3));
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[0][0], Block::Para(i) if i.text == "Hotel A: €120"));
        assert!(matches!(&items[0][1], Block::List { start: None, items } if items.len() == 1));
    }

    #[test]
    fn headings_code_quotes_and_rules() {
        let b = parse("## Result\n\n```sh\nls -la\n```\n\n> careful\n\n---\n");
        assert!(matches!(&b[0], Block::Heading(2, i) if i.text == "Result"));
        assert_eq!(b[1], Block::Code("ls -la".into()));
        assert!(matches!(&b[2], Block::Quote(q) if matches!(&q[0], Block::Para(i) if i.text == "careful")));
        assert_eq!(b[3], Block::Rule);
    }

    #[test]
    fn plain_text_is_one_paragraph() {
        let b = parse("Done.");
        assert_eq!(b.len(), 1);
        assert_eq!(para(&b).text, "Done.");
    }
}
