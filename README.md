<p align="center">
  <img src="docs/hero.png" alt="Glide: its panel answering in Markdown, asking a question, and hearing a correction mid-task" width="100%">
</p>

<p align="center">
  <a href="https://github.com/M0xoo/glide/releases/latest/download/Glide.dmg"><img src="https://img.shields.io/badge/Download_for_Mac-Glide.dmg-8f9bff?style=for-the-badge&logo=apple&logoColor=white" alt="Download Glide for Mac (.dmg)" height="44"></a>
  <br>
  <sub>macOS 26+ · Apple silicon · signed and notarized · <a href="https://github.com/M0xoo/glide/releases/latest/download/Glide.zip">.zip</a> · <a href="https://github.com/M0xoo/glide/releases/latest">what's new</a> · <a href="https://mokh.xyz/glide/">website</a></sub>
</p>

# Glide

**A Mac assistant you watch and talk to while it works.** Tell Glide what you want, by typing or
talking, and it does it on your screen: it opens apps, clicks, types and reads, while you can
see every move. You can cut in at any time ("no, the other one"), take the mouse back, or let it
keep going while you do something else.

It runs on a **subscription you already have**: Claude through the `claude` CLI (the default),
ChatGPT through the `codex` CLI, or Google through the `gemini` or `agy` (Antigravity) CLI. No
API key and no extra account. You can also bring an OpenAI or OpenRouter key, or run a model on your Mac with
[Ollama](https://ollama.com). Pick one in the menu bar under **Model…**. It's a native app
written in Rust, with a GPU-rendered UI built on [Rune](https://github.com/anomalyco/rune).

> **Status:** early and moving fast. It works end to end on macOS, but expect rough edges.

## What it's like

- **One slim line at the bottom of the screen.** The panel is a status dot, an input field and
  one button. Everything else happens where the work happens: on your screen. Drag the panel
  anywhere; it stays there.
- **You see where it's going, not a running commentary.** Before each click, a ring shows where
  it will land. Glide draws marks only when pointing is the point. A click, typing or a page
  opening needs no caption, so you don't get one.
- **Talk to it, even mid-task.** The mic is on hands-free by default, or you can hold **right ⌥**
  to talk. Speech is recognized on your Mac; with Claude, by Claude Code's dictation too ([below](#who-hears-you)). Glide waits for you to finish your thought before
  acting: a pause after "open Safari and…" doesn't send half an instruction. While you talk,
  Glide holds its next action, so it never clicks something you're telling it not to.
- **It starts while you're still talking.** Say "make a folder called Trips and then open TextEdit
  and write…" and the folder is being made while you're still talking. A small, fast model
  (Haiku with Claude) is asked, as you speak, whether the first thing you asked for is complete
  and can start. Mid-task too. The agent still gets your whole request, once. See
  [docs/chunking.md](docs/chunking.md).
- **It hears you, not your Mac.** What the Mac plays (a video, music, a call) is cancelled out
  of the mic, and every word you say counts, the softly said ones too. The numbers behind it are
  in [docs/voice-measurements.md](docs/voice-measurements.md).
- **It learns how you're heard.** Say "no, I said Figma" after it heard "sigma", and from then
  on "sigma" is Figma, without asking the model. The words it learned are in the menu bar
  (edit or forget them), and stay on your Mac. It learns how long you pause mid-thought too, so
  it waits for you if you pause long and doesn't keep you waiting if you don't. Nothing to set
  up. To teach it faster, **Train Glide to your voice…** in the menu bar shows phrases with your
  own apps to read aloud, learns each name it mishears, and stops whenever you click Done. See
  [docs/learning.md](docs/learning.md).
- **It remembers what you tell it.** Say "when I say the stash I mean my Reports folder" once, and
  "put it in the stash" works in every session after. What it keeps is a short list in the menu
  bar, for you to read, edit or forget.
- **Quick on its feet.** It waits for
  the screen to settle instead of for a fixed time, so a step costs about the model's answer
  and little more. The numbers are in [docs/speed.md](docs/speed.md).
- **Corrections land where they belong.** "No, Tuesday", "also a window seat" and "forget the
  hotel" change the plan in flight instead of starting a new task.
- **Answers in full.** When the answer isn't on screen (a price, a finding, a summary, what's in
  the area you selected), the agent shows it in the panel as Markdown: lists, bold, code and
  links. It decides what's worth telling you; Glide doesn't filter it. Long answers scroll.
- **It asks before anything risky.** Before sending, paying or deleting, a question card opens
  with the choices spelled out. Answer with a click, by typing, or by voice.
- **You're always in charge.** Move the mouse or type, and Glide pauses.
  Press **Esc twice** to stop it. Its panel and marks are hidden from its own screenshots.

<p align="center">
  <img src="docs/stage.png" alt="On screen: a ring on the button Glide is about to click, and a labelled mark it drew" width="85%">
  <br><sub>On your screen: a ring on what Glide is about to click, and a mark it drew to point something out.</sub>
</p>

<details>
<summary><b>Every panel state</b></summary>
<p align="center"><img src="docs/states.png" alt="The panel's states: idle, listening, hearing you, working, talking mid-task, typing, you took over, first run" width="420"></p>
</details>

## Requirements

- **macOS 26 or later on Apple silicon.** Voice input uses Apple's on-device SpeechAnalyzer,
  which is new in macOS 26.
- **A model to run on.** One of these (switch any time in the menu bar under **Model…**):
  - **[Claude Code](https://docs.anthropic.com/en/docs/claude-code)** signed in to your
    subscription (the default): run `claude` once in a terminal and sign in.
  - **[Codex CLI](https://github.com/openai/codex)** signed in to your ChatGPT plan: `codex login`.
  - **[Gemini CLI](https://github.com/google-gemini/gemini-cli)**: `npm install -g @google/gemini-cli`,
    then run `gemini` once to sign in.
  - **[Antigravity CLI](https://antigravity.google)** (`agy`) signed in to your Google account:
    run `agy` once and sign in. Gemini and Claude models, each at low to extra-high effort.
  - **An OpenAI or OpenRouter API key**, pasted into the Model sheet. It's kept in your
    Keychain, never in Glide's settings file.
  - **[Ollama](https://ollama.com)** on this Mac: `brew install ollama`, `ollama serve`, and
    `ollama pull` a model that takes pictures and calls tools. Nothing leaves your Mac; small
    models are slower and much less reliable at driving apps than the hosted ones.

  Glide looks for each CLI in `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin`, then on
  your `PATH`. `GLIDE_CLAUDE_BIN`, `GLIDE_CODEX_BIN`, `GLIDE_GEMINI_BIN` and `GLIDE_AGY_BIN` point it
  elsewhere.
  Whichever you pick, the agent only gets Glide's own tools and web lookups: never a shell or
  your files.
- To build from source: a recent stable **[Rust](https://rustup.rs)** toolchain.
- To build from source: **Xcode** (not only the Command Line Tools) for the Swift speech helper. Without it,
  Glide still builds and works; voice input just reports itself unavailable.

## Download

**[Download Glide.dmg](https://github.com/M0xoo/glide/releases/latest/download/Glide.dmg)**, open
it and drag Glide to Applications. It's signed with a Developer ID and notarized by Apple, so it
opens without warnings. You still need a model to run on (above), and the permissions below. Every version is on the
[releases page](https://github.com/M0xoo/glide/releases), and the download site is
[mokh.xyz/glide](https://mokh.xyz/glide/).

**Updates.** Glide checks for a new release once a day; **Check for Updates…** in the menu-bar
menu checks now. When there is one, the menu offers **Install Glide x.y.z and Relaunch**: Glide
downloads it from GitHub Releases and installs it only if the checksum, the Developer ID
signature and Apple's notarization check out. Your permissions carry over. (From 0.3.0 on; earlier
versions: replace Glide in Applications by hand once.)

## Build from source

```sh
git clone https://github.com/M0xoo/glide.git
cd glide
scripts/bundle.sh release --install
```

That builds `Glide.app`, signs it, copies it to `/Applications` and opens it. Glide shows up in
the Dock and in the menu bar.

### Permissions

**Grant permissions on first run.** The panel says *Needs permissions*: press **Grant** and turn
Glide on in System Settings › Privacy & Security:

| Permission | Why |
|---|---|
| **Accessibility** | To read apps and click and type in them. |
| **Screen Recording** | To look at the screen when an app has no accessibility info. |
| **Microphone** | Voice input ([who hears you](#who-hears-you)). |

The first time you talk, macOS may download the speech model for your language. Glide uses
your system language, or English.

### Who hears you

Apple's speech recognition on your Mac always listens: it tells when you're done, and shows your
words as you say them. Who else writes them down depends on the model Glide runs on:

- **Claude:** Claude Code's own [voice dictation](https://code.claude.com/docs/en/voice-dictation)
  writes them down, as you say them and at the end, because it gets names, accents and technical
  words right more often. What Glide starts while you talk goes by its words. The sound goes to
  Anthropic, only from when you start talking until you pause (another loud sound can open it
  for a second or two); a quiet room isn't sent. It needs the claude.ai sign-in you already use, doesn't count against your usage, and isn't kept
  in your Claude Code history. Glide runs a second, hidden `claude` for it (about 250 MB of
  memory). Commands of one or two words, languages it doesn't know, and any time it doesn't
  answer within a moment use Apple's words instead.
- **Codex:** Codex's live voice (what `/voice` uses) writes them down. It needs a ChatGPT plan
  that has it (Plus, Pro, Business, Enterprise or Edu; not Free, not an API key) and it counts
  against that plan's Codex usage, at OpenAI's rate of about $0.05 a minute: the call starts with
  your first words and ends 20 seconds after your last. The sound goes to OpenAI only while you
  talk. Commands of one or two words, and any time it doesn't answer within a moment, use Apple's
  words.
- **Any other model:** Apple's words are used, and no audio leaves your Mac.

To keep audio on your Mac with Claude and Codex too, start Glide with `GLIDE_AGENT_VOICE=off`.

**Releasing a signed build.** With a *Developer ID Application* certificate, `bundle.sh` signs
with the hardened runtime. Add `--notarize` (with `GLIDE_NOTARY_PROFILE`, or `GLIDE_NOTARY_KEY`,
`GLIDE_NOTARY_KEY_ID` and `GLIDE_NOTARY_ISSUER` for an App Store Connect API key) to notarize
and staple it. Then `scripts/dmg.sh` makes the notarized `Glide.dmg` and `Glide.zip` for a
GitHub release.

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
| **⌥⇧Space** | Point Glide at something: drag over an area or click a thing (or use the panel's ⌜⌟ button), then ask, *"what's this?"*. Esc lets go. |
| **"this", "here"** | With nothing picked, Glide takes what's under your pointer. |
| **"Point at it"** | When words won't do ("which photo?"), Glide asks you to point: the picker opens with its question. Drag or click to answer, or just say it. |
| **Return** | Send what you typed. |
| **When Glide asks** | **Return** takes the highlighted answer; the arrow keys or **1**–**4** pick another. Or just type or say yours. |
| **Talk** | The mic is on by default: just speak. Turn it off with the panel's mic button, there whatever Glide is doing, or from the menu bar. |
| **Hold right ⌥** | Push to talk, when the mic is off. |
| **Move the mouse or type** | Take control; Glide pauses. Press **Continue** (or say "continue") to hand it back, or **Done** (or say "never mind", "I'm done with this task") to drop the task and start on something else. |
| **Esc Esc** | Stop the task. |
| **Menu bar** | Show Glide, turn hands-free listening on or off, train Glide to your voice, stop, continue or drop the task, update Glide, quit. |

Things to try:

- *"Find the March invoice from Acme in my mail and add its total to the Q1 budget sheet."*
- *"Open Safari and look up the weather in Porto"*, and then, while it's typing: *"actually,
  Lisbon"*.
- *"Check hotel prices in Lisbon for 12–14 April"*: research tasks run in the background and the
  answer shows up in the panel.
- *"Work out the cheapest order for these jobs and write it at the end, and make a folder for each"*:
  the hard part goes to a stronger model (Opus, with Claude) while Glide gets on with the rest, and
  its answer goes in when it comes. The panel shows it thinking; × stops it. Pick the model, or turn
  it off, under **Hard questions** in the Model sheet.

Settings and the panel's position live in `~/Library/Application Support/Glide/`. To use a
different model, change `"model"` in `settings.json` (default `sonnet`).

## How it works

```
app (Rune UI) ─── panel · on-screen stage · Dock and menu bar
   ├── glide-update     new releases from GitHub: checked, verified, swapped in, relaunched
   │
glide-engine ──── the conductor: task stack, routing what you say, review gates,
   │              takeover, voice turn-taking, background tasks
   ├── glide-provider   the model: Claude Code, Codex and Gemini CLIs, or OpenAI-compatible
   │                    APIs (OpenAI, OpenRouter, Ollama) with Glide running the loop
   ├── glide-mcp        the tools Glide gives the model (observe, act, ask, confirm, …)
   ├── glide-desktop    macOS: accessibility tree, input events, screenshots, input watch
   └── glide-voice      streaming speech-to-text (a small Swift helper around SpeechAnalyzer, and
                        Claude Code's dictation when Glide runs on Claude)
glide-core ────── the pure model of it all: tasks, intents, "keep going" rules,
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

### End-to-end tests

`scripts/e2e.sh` runs Glide on your Mac with the real mic, the real speakers and the real app,
and checks it hears you whole and nothing else: a video or music playing on the Mac stays out, a
request said in two parts with a pause, or with its end said softly, goes to the agent as one
request with every word. It also checks that a request said over a playing video reaches the
agent once, intact, and that an older Glide updates itself from its menu to the latest release
(and a Glide it can't write to stays as it was). In these, Claude is replaced by a stub that only
records, so nothing happens on screen. Each case logs its measurements (word error rate, how loud each heard segment was,
latency) to `target/e2e/report.jsonl`, to compare runs before and after a change.

`scripts/e2e.sh sim` and `scripts/e2e.sh quiet` measure the same things without this Mac's
screen, keyboard, mic or speakers: the agent cases on a simulated Mac (`crates/glide-sim`), and
the voice cases with a virtual mic. They can run while you use the computer
([docs/speed.md](docs/speed.md)).

The `agent` suite runs Glide with the real agent on your subscription and checks the result on
screen and on disk: a note typed in TextEdit, a sum worked out in Calculator and answered in the
panel, a folder made in Finder, a request corrected mid-task, a pause when you move the mouse
(and picking up again on "continue"), and a question before anything goes to the Trash. Requests
are typed into the panel the way you would (⌥Space, the words, Return). Glide records what it
did to `GLIDE_TRACE` (phases, tool calls, questions, answers); each case logs its time, tool
calls, turns and cost.

The `game` suite plays 2048 (play2048.co, in a Chrome window with a profile of its own) by voice:
"down", "right arrow" and "left" said into the mic must each press that key, with no trip to the
model, and "keep going" must have Glide play on until the game is over, without stopping to ask.
It measures what you feel: from the end of your words to Glide's first key (about 0.3–0.5 s for an
arrow, about 5 s for the agent's first move). The case's words are `say` recordings fed into the
mic signal with the room left out, so someone talking nearby doesn't decide the result.

`scripts/vocab-bench.sh` measures how well Glide hears screen commands, offline: 62 commands
("open Figma", "click Reply All", "press command shift T", "scroll to the bottom") said by six
system voices, transcribed by Apple Speech clean and with noise, and scored as heard, after
Glide's vocabulary correction (app names, keys, its commands and the labels on screen, matched
by sound), and with the recognizer's other readings considered. It also counts commands the
correction made worse or changed into another wrong name, which must stay near 0. On clean
speech, 88.7% of the commands are heard right as-is and 93.8% after correction; with noise at
10 dB SNR (random, so it moves a few points between runs), 58.9% and 70.2%. A lone direction
said mid-game presses its key 21 times in 24 clean; the misses are all "up", which the
recognizer hears as "oh" or "huh" ("press up" and "swipe up" land 6 in 6).

```sh
scripts/e2e.sh            # everything (about 3 minutes; sets the volume to 70% and restarts Glide, then puts both back)
scripts/e2e.sh voice      # the speech helper only
scripts/e2e.sh update     # updating from the menu (downloads the latest release; the terminal needs Accessibility)
scripts/e2e.sh agent      # real tasks on screen with the real agent (uses your Claude; hands off the mouse while it runs)
scripts/e2e.sh game       # 2048 by voice to the end (real agent, 3–5 minutes, about $1 of usage)
scripts/vocab-bench.sh    # how well screen commands are heard, raw and corrected (offline, about 5 minutes)
GLIDE_E2E_VIDEO=1 cargo test -p glide-e2e --test calibrate -- --ignored --nocapture   # your own voice, over a video
```

They need Glide's Microphone permission for the certificate Glide is signed with; `agent` and
`game` also need Accessibility and Screen Recording (set `GLIDE_SIGN_IDENTITY` to the identity
your granted Glide is signed with to reuse its permissions).

## License

MIT. See [LICENSE](LICENSE).
