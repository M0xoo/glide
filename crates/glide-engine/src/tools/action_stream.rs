//! The actions of an `act` call as the model writes them: each element of its `actions` list
//! comes out the moment its JSON object closes, while the rest is still being written. Glide
//! runs it then, instead of after the whole call (as Skydive's client runs each command when
//! it's `ready`).

/// Feed it the tool call's input text piece by piece; it hands back each complete action.
#[derive(Debug, Default)]
pub struct ActionStream {
    buf: String,
    /// Where scanning resumes.
    pos: usize,
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// The last string read at the top level (a key, once `:` follows).
    last_string: Option<String>,
    string_start: usize,
    key: Option<String>,
    /// Inside the top-level `actions` list.
    in_actions: bool,
    /// Where the action being written began.
    object_start: Option<usize>,
}

impl ActionStream {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `more` of the input; returns the actions it completed, in order.
    pub fn push(&mut self, more: &str) -> Vec<serde_json::Value> {
        self.buf.push_str(more);
        let mut done = Vec::new();
        let bytes = self.buf.as_bytes();
        let mut i = self.pos;
        while i < bytes.len() {
            let c = bytes[i];
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if c == b'\\' {
                    self.escaped = true;
                } else if c == b'"' {
                    self.in_string = false;
                    if self.depth == 1 {
                        self.last_string = Some(self.buf[self.string_start..i].to_string());
                    }
                }
                i += 1;
                continue;
            }
            match c {
                b'"' => {
                    self.in_string = true;
                    self.string_start = i + 1;
                }
                b':' if self.depth == 1 => self.key = self.last_string.take(),
                b',' if self.depth == 1 => self.key = None,
                b'{' | b'[' => {
                    self.depth += 1;
                    if c == b'[' && self.depth == 2 && self.key.as_deref() == Some("actions") {
                        self.in_actions = true;
                    } else if c == b'{' && self.depth == 3 && self.in_actions {
                        self.object_start = Some(i);
                    }
                }
                b'}' | b']' => {
                    if c == b'}' && self.depth == 3 && self.in_actions {
                        if let Some(start) = self.object_start.take() {
                            if let Ok(v) = serde_json::from_str(&self.buf[start..=i]) {
                                done.push(v);
                            }
                        }
                    }
                    if c == b']' && self.depth == 2 {
                        self.in_actions = false;
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                _ => {}
            }
            i += 1;
        }
        self.pos = i;
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(pieces: &[&str]) -> Vec<Vec<serde_json::Value>> {
        let mut s = ActionStream::new();
        pieces.iter().map(|p| s.push(p)).collect()
    }

    #[test]
    fn each_action_comes_out_when_its_object_closes() {
        let got = feed(&[
            "{\"actions\": [{\"do\": \"open_app\", \"na",
            "me\": \"TextEdit\"}, {\"do\":\"ty",
            "pe\",\"text\":\"Buy milk\"}",
            "], \"observe_after\": false}",
        ]);
        assert_eq!(got[0], Vec::<serde_json::Value>::new());
        assert_eq!(got[1], vec![json!({"do": "open_app", "name": "TextEdit"})]);
        assert_eq!(got[2], vec![json!({"do": "type", "text": "Buy milk"})]);
        assert!(got[3].is_empty());
    }

    #[test]
    fn braces_and_quotes_inside_strings_dont_count() {
        let got = feed(&["{\"actions\":[{\"do\":\"type\",\"text\":\"a } \\\" ] {\"},", "{\"do\":\"key\",\"combo\":\"cmd+s\"}]}"]);
        assert_eq!(got[0], vec![json!({"do": "type", "text": "a } \" ] {"})]);
        assert_eq!(got[1], vec![json!({"do": "key", "combo": "cmd+s"})]);
    }

    #[test]
    fn nested_objects_stay_inside_their_action() {
        let got = feed(&["{\"actions\":[{\"do\":\"click\",\"target\":{\"x\":1,\"y\":2}}]}"]);
        assert_eq!(got[0], vec![json!({"do": "click", "target": {"x": 1, "y": 2}})]);
    }

    #[test]
    fn only_the_actions_list_counts() {
        let got = feed(&["{\"why\":{\"do\":\"click\"},\"list\":[{\"do\":\"x\"}],\"actions\":[{\"do\":\"key\",\"combo\":\"a\"}]}"]);
        assert_eq!(got[0], vec![json!({"do": "key", "combo": "a"})]);
    }

    #[test]
    fn one_byte_at_a_time_gives_the_same() {
        let text = "{\"actions\":[{\"do\":\"open_app\",\"name\":\"Notes\"},{\"do\":\"key\",\"combo\":\"cmd+n\"}]}";
        let mut s = ActionStream::new();
        let all: Vec<serde_json::Value> = text.chars().flat_map(|c| s.push(&c.to_string())).collect();
        assert_eq!(all, vec![json!({"do": "open_app", "name": "Notes"}), json!({"do": "key", "combo": "cmd+n"})]);
    }
}
