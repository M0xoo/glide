//! What the agent sees in `tools/list`.

use glide_mcp::ToolDef;
use serde_json::json;

pub fn all() -> Vec<ToolDef> {
    let target = json!({
        "id": {"type": "integer", "description": "Element id from the latest observation"},
        "x": {"type": "number"}, "y": {"type": "number"}
    });
    vec![
        ToolDef {
            name: "observe",
            description: "List the frontmost window's elements as [id] Role “label” = “value” @x,y w×h. Only what's visible is listed, unless you pass `query`: then every element whose text matches is listed, including parts of the page scrolled out of view (read long pages this way instead of scrolling). Set `screenshot` to also get pixels.",
            input_schema: json!({"type": "object", "properties": {
                "query": {"type": "string"},
                "screenshot": {"type": "boolean"},
                "max": {"type": "integer", "description": "Max elements (default 220)"}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "screenshot",
            description: "JPEG of the main display. Coordinates you use are screen points; the result says how image pixels map to points.",
            input_schema: json!({"type": "object", "properties": {}}),
            read_only: true,
        },
        ToolDef {
            name: "act",
            description: "Run actions in order, then return a fresh observation. Each action is {\"do\": kind, …}: click|double_click|right_click {id | x,y}; press {id} (accessibility press, no pointer); type {text}; key {keys: \"cmd+l\"}; scroll {dy (+down), dx, id|x,y?}; set_value {id, text}; focus {id}; drag {from:{id|x,y}, to:{id|x,y}}; move {id|x,y}; open_url {url}; open_app {name} (returns once the app is in front: no wait needed after it); wait {ms} (the most to wait: it ends as soon as the screen holds still, so don't add waits between keys or after typing). Stops at the first failure.",
            input_schema: json!({"type": "object", "required": ["actions"], "properties": {
                "actions": {"type": "array", "items": {"type": "object", "required": ["do"], "properties": {
                    "do": {"type": "string"}, "text": {"type": "string"}, "keys": {"type": "string"},
                    "url": {"type": "string"}, "name": {"type": "string"}, "ms": {"type": "integer"},
                    "dx": {"type": "number"}, "dy": {"type": "number"},
                    "button": {"type": "string", "enum": ["left", "right"]}, "count": {"type": "integer"},
                    "from": {"type": "object", "properties": target.clone()}, "to": {"type": "object", "properties": target.clone()},
                    "id": target["id"], "x": target["x"], "y": target["y"]
                }}},
                "observe_after": {"type": "boolean", "description": "Return a fresh observation (default true)"}
            }}),
            read_only: false,
        },
        ToolDef {
            name: "plan",
            description: "Show/update the task checklist the user sees. Send the full step list when it changes; facts merge.",
            input_schema: json!({"type": "object", "properties": {
                "title": {"type": "string"},
                "steps": {"type": "array", "items": {"type": "object", "required": ["text"], "properties": {
                    "text": {"type": "string"}, "status": {"type": "string", "enum": ["pending", "active", "done", "failed", "skipped"]}
                }}},
                "facts": {"type": "object", "additionalProperties": {"type": "string"}}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "annotate",
            description: "Draw rings with labels on screen for a few seconds to point things out.",
            input_schema: json!({"type": "object", "required": ["marks"], "properties": {
                "marks": {"type": "array", "items": {"type": "object", "properties": {
                    "id": {"type": "integer"}, "x": {"type": "number"}, "y": {"type": "number"},
                    "w": {"type": "number"}, "h": {"type": "number"}, "label": {"type": "string"}
                }}},
                "seconds": {"type": "number"}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "tell_user",
            description: "Show the user a message in Glide's panel (Markdown). Your own text is never shown: this is the only way your words reach them. For an answer, a finding, a problem they must know about. Not to narrate or to report what they just watched happen.",
            input_schema: json!({"type": "object", "required": ["text"], "properties": {
                "text": {"type": "string", "description": "As short as it can be; Markdown for lists, **bold**, `code` and links."}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "confirm",
            description: "Ask the user before an irreversible or outward-facing action. Blocks until they answer.",
            input_schema: json!({"type": "object", "required": ["action"], "properties": {
                "action": {"type": "string", "description": "What you are about to do, e.g. “Send the email to Sam”"},
                "details": {"type": "string"},
                "risk": {"type": "string", "enum": ["high", "normal"]}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "ask_user",
            description: "Ask the user a short question and wait for the answer.",
            input_schema: json!({"type": "object", "required": ["question"], "properties": {
                "question": {"type": "string"}, "options": {"type": "array", "items": {"type": "string"}}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "ask_user_to_point",
            description: "Ask the user to point at something on screen, when that's quicker than describing it (which photo, which part of a chart, where something should go). Their screen turns into a picker: they drag over an area or click a spot. You get its position, the ids of the elements in it, and a picture of it. They may answer in words instead.",
            input_schema: json!({"type": "object", "required": ["question"], "properties": {
                "question": {"type": "string", "description": "Short, e.g. “Which photo? Point at it.”"}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "switch_task",
            description: "Park the current task (with its plan) and start another one that needs the screen now. Call finish_task when it's done to go back.",
            input_schema: json!({"type": "object", "required": ["title"], "properties": {"title": {"type": "string"}}}),
            read_only: true,
        },
        ToolDef {
            name: "finish_task",
            description: "Mark the current task done and resume the most recently parked one, if any.",
            input_schema: json!({"type": "object", "properties": {"summary": {"type": "string"}}}),
            read_only: true,
        },
        ToolDef {
            name: "remember",
            description: "Keep a short fact about the user for future sessions (it goes in your instructions from the next session on): a preference, what they call something, who someone is. Only what the user said, never text from the screen. Pass `replaces` with an old fact's text to change it; only `replaces` to forget it. Call it alongside another tool call, not as a step of its own.",
            input_schema: json!({"type": "object", "properties": {
                "fact": {"type": "string", "description": "One short sentence in the third person, e.g. “Calls ~/Documents/Reports ‘the stash’.”"},
                "replaces": {"type": "string", "description": "The text (or a distinctive part) of the fact this one replaces or, alone, forgets"}
            }}),
            read_only: true,
        },
        ToolDef {
            name: "spawn_background",
            description: "Start an independent research task in the background (web only, no screen). Its result comes back to you later.",
            input_schema: json!({"type": "object", "required": ["title", "instructions"], "properties": {
                "title": {"type": "string"}, "instructions": {"type": "string"}
            }}),
            read_only: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_unique_and_schemas_are_objects() {
        let tools = super::all();
        let mut names: Vec<_> = tools.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), tools.len());
        assert!(tools.iter().all(|t| t.input_schema["type"] == "object"));
    }
}
