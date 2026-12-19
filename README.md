<p align="center">
  <img src="docs/hero.png" alt="Glide: its panel answering in Markdown, asking a question, and hearing a correction mid-task" width="100%">
</p>

# Glide

**A Mac assistant you watch and talk to while it works.** Tell Glide what you want, by typing or
talking, and it does it on your screen: it opens apps, clicks, types and reads, while you can
see every move. You can cut in at any time ("no, the other one"), take the mouse back, or let it
keep going while you do something else.

It runs on the **Claude subscription you already have**, through the `claude` CLI. There's no
API key and no extra account. It's a native app written in Rust, with a GPU-rendered UI built
on [Rune](https://github.com/anomalyco/rune).

> **Status:** early and moving fast. It works end to end on macOS, but expect rough edges.

## What it's like

- **One slim line at the bottom of the screen.** The panel is a status dot, an input field and
  one button. Everything else happens where the work happens: on your screen. Drag the panel
  anywhere; it stays there.
- **You see where it's going, not a running commentary.** Before each click, a ring shows where
  it will land. Glide draws marks only when pointing is the point. A click, typing or a page
  opening needs no caption, so you don't get one.
- **Talk to it, even mid-task.** The mic is on hands-free by default, or you can hold **right ⌥**
  to talk. Speech is recognized on your Mac. Glide waits for you to finish your thought before
  acting: a pause after "open Safari and…" doesn't send half an instruction. While you talk,
  Glide holds its next action, so it never clicks something you're telling it not to.
- **Corrections land where they belong.** "No, Tuesday", "also a window seat" and "forget the
  hotel" change the plan in flight instead of starting a new task.
- **Answers in full.** When the answer isn't on screen (a price, a finding, a summary), Glide
  shows it in the panel as Markdown: lists, bold, code and links. Long answers scroll.
- **It asks before anything risky.** Before sending, paying or deleting, a question card opens
  with the choices spelled out. Answer with a click, by typing, or by voice.
- **You're always in charge.** Move the mouse or type, and Glide pauses ("You have control").
  Press **Esc twice** to stop it. Its panel and marks are hidden from its own screenshots.

<p align="center">
  <img src="docs/stage.png" alt="On screen: a ring on the button Glide is about to click, and a labelled mark it drew" width="85%">
  <br><sub>On your screen: a ring on what Glide is about to click, and a mark it drew to point something out.</sub>
</p>

<details>
<summary><b>Every panel state</b></summary>
<p align="center"><img src="docs/states.png" alt="The panel's states: idle, listening, hearing you, your words live, working, typing, you took over, first run" width="420"></p>
</details>

## Requirements

- **macOS 26 or later on Apple silicon.** Voice input uses Apple's on-device SpeechAnalyzer,
  which is new in macOS 26.
- **[Claude Code](https://docs.anthropic.com/en/docs/claude-code), signed in to your
  subscription.** Run `claude` once in a terminal and sign in. Glide looks for it in
  `~/.local/bin`, `~/.claude/local`, `/opt/homebrew/bin` and `/usr/local/bin`, then on your
  `PATH`. Set `GLIDE_CLAUDE_BIN=/path/to/claude` to point it elsewhere.
- **A recent stable [Rust](https://rustup.rs)** toolchain to build.
- **Xcode** (not only the Command Line Tools) to build the Swift speech helper. Without it,
  Glide still builds and works; voice input just reports itself unavailable.

## Setup

```sh
git clone https://github.com/M0xoo/glide.git
cd glide
scripts/bundle.sh release --install
```

That builds `Glide.app`, signs it, copies it to `/Applications` and opens it. Glide shows up in
the Dock and in the menu bar.

**Grant permissions on first run.** The panel says *Needs permissions*: press **Grant** and turn
Glide on in System Settings › Privacy & Security:

| Permission | Why |
|---|---|
| **Accessibility** | To read apps and click and type in them. |
| **Screen Recording** | To look at the screen when an app has no accessibility info. |
| **Microphone** | Voice input. Speech is recognized on this Mac. |

The first time you talk, macOS may download the speech model for your language. Glide uses
your system language, or English.

**Keep your grants across rebuilds.** macOS ties permissions to the app's code signature. An
ad-hoc signature changes on every build, so each build would need permissions again.
`bundle.sh` signs with the first identity it finds: *Developer ID Application*, *Apple
Development*, or a self-signed code-signing certificate named **Glide Local Signing**. To make
one, open Keychain Access › Certificate Assistant › Create a Certificate, name it `Glide Local
Signing`, and set its type to *Code Signing*. You can also use your own identity with
`GLIDE_SIGN_IDENTITY="…" scripts/bundle.sh`.

## Using it

| | |
|---|---|
| **⌥Space** | Show the panel, ready to type. The Dock icon does the same. |
| **Return** | Send what you typed. |
| **Talk** | The mic is on by default: just speak. Turn it off with the panel's mic button or from the menu bar. |
| **Hold right ⌥** | Push to talk, when the mic is off. |
| **Move the mouse or type** | Take control; Glide pauses. Press **Continue** (or say "continue") to hand it back. |
| **Esc Esc** | Stop the task. |
| **Menu bar** | Show Glide, turn hands-free listening on or off, stop or continue the task, quit. |

Things to try:

- *"Find the March invoice from Acme in my mail and add its total to the Q1 budget sheet."*
- *"Open Safari and look up the weather in Porto"*, and then, while it's typing: *"actually,
  Lisbon"*.
- *"Check hotel prices in Lisbon for 12–14 April"*: research tasks run in the background and the
  answer shows up in the panel.

Settings and the panel's position live in `~/Library/Application Support/Glide/`. To use a
different model, change `"model"` in `settings.json` (default `sonnet`).

## How it works

```
app (Rune UI) ─── panel · on-screen stage · Dock and menu bar
   │
glide-engine ──── the conductor: task stack, routing what you say, review gates,
   │              takeover, voice turn-taking, background tasks
   ├── glide-provider   the model, through the `claude` CLI (stream-json); one trait, so
   │                    other CLIs can be added
   ├── glide-mcp        the tools Glide gives the model (observe, act, ask, confirm, …)
   ├── glide-desktop    macOS: accessibility tree, input events, screenshots, input watch
   └── glide-voice      streaming speech-to-text (a small Swift helper around SpeechAnalyzer)
glide-core ────── the pure model of it all: tasks, intents, the quiet-stage rules,
                  end-of-turn timing. No I/O, fully unit-tested.
```

- **Observe first, through accessibility.** Glide reads the app's accessibility tree, which is
  fast and precise, and takes a screenshot only when an app doesn't expose one. Actions are
  batched, so one round trip can click, type and confirm.
- **The model routes, the rules guard.** Claude decides what your words mean for the plan.
  Stopping, taking over and confirming risky actions are decided by deterministic code, never by
  the model.
- **Voice that knows when you're done.** The mic stays open between turns. How long a pause ends
  your turn depends on how finished your words sound: about 0.7s after "stop", 1.1s after a
  full sentence, and up to 2.8s after "and…" or "um".

## Development

```sh
cargo test --workspace                  # unit tests, plus a real speech-recognition run on macOS
cargo clippy --workspace --all-targets
cargo run -p glide-engine --example headless -- "your task"   # the real engine, no UI
GLIDE_PREVIEW=panel cargo run -p glide -- --snap out.png --scene answer   # render a panel state
scripts/shots.sh                        # re-render every screenshot in shots/ and docs/
swift scripts/icons.swift app/assets    # redraw the app and menu-bar icons
```

## License

MIT, as declared in `Cargo.toml`.
