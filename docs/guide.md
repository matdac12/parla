# Parla user guide

Everything about using Parla once it is installed. For installing, see the
[README](../README.md); for building from source, see [development](development.md).

## Live dictation

Cloud streaming and live captions are enabled by default. The original recording
pill keeps its appearance and position; a separate, subdued two-line preview
appears above it once words arrive. Recent words can change as recognition
settles. Nothing is typed into the focused app during recording: Parla pastes
the complete final transcript once you stop. Esc cancels while recording, and
after you stop until the paste.

Settings → Live dictation lets you disable captions independently of streaming,
or return to whole-clip transcription. OpenAI uses `gpt-live-transcribe` for
streaming; its batch model remains separately configurable. Language detection
stays automatic unless you explicitly configured a provider language.

The full recording is retained. If the connection fails, the queue overflows,
or a usable final result does not arrive within the bounded wait, Parla sends
the saved clip through the existing batch path. Local Parakeet and
retries continue using whole clips. Latency records include the model and
`streaming`, `batch` or `batch_fallback` mode.

## Using Parla

### The Parla window

**Open Parla** in the tray opens the main window: a sidebar on the left with a
**Ready · <engine>** status line (the active provider, or the local model's name),
then **Home**, **History**, **Timings** and five settings pages.

- **Home** shows your shortcut (push to talk, hands-free, cancel) as set in
  Settings, with a **Test mic** button that does what the tray item does. When the
  newest dictation failed, a banner offers **Retry** (while its recording is
  still saved) and **Dismiss** (hides it for that failure). Below are lifetime
  totals (words dictated, dictations, audio time, cost with the yearly projection
  against Wispr Flow's $144) and the five most recent dictations, command
  runs and Draw sessions.
- **History** lists dictations newest first, grouped by day: time, transcript
  (two lines; click to expand), provider, audio length and word count, with
  **Copy** on hover. [Command runs](#command-mode-experimental) sit among them
  with an orange **Command** tag: the instruction, then the outcome (**Edit
  shown in the Card**, **Answer shown in the Card**, **Opened <host>**,
  **Reminder set**, **Failed: …** or **Cancelled**; older rows may read **Reply pasted**), the
  LLM model and the instruction's audio length; **Copy** copies the reply
  whenever there is one. [Draw sessions](#draw-mode) sit among them too, with
  a red **Draw** tag: what the session copied, then the provider, the number
  of Shots, the audio length, how long after finishing it was copied, and any
  error; **Copy** copies the text again. A search box (transcripts and instructions) and an **All /
  Failed** filter narrow the loaded rows, new ones appear at the top as they
  finish, and **Show older** loads more (200 at a time, up to 2000). Failed
  dictations are red; the newest one, while its recording is still saved, has
  **Retry**, which transcribes the saved clip and adds the result to the list
  (nothing is pasted, since the focus is Parla itself). **Clear history…**
  truncates the file after a confirmation.
- **Timings** shows the dictations among the loaded rows (command runs and Draw
  sessions are left out) as a latency log: median, fastest and slowest key-up-to-pasted tiles, one
  stacked bar per dictation (Ready, Transcribe, Paste; see [History](#history))
  with its total, and the full table behind **Table view**.

The totals are kept in `stats.json` next to `history.jsonl`, so clearing the
history does not reset them. A word is a whitespace-separated token of a
transcript that was pasted successfully; failures, command runs, Draw sessions and benchmark
rows from older versions are not counted, so words, dictations and audio time are about dictation
only. On first run the counters start from whatever is already in
`history.jsonl`, by the same rules.
Counter updates appear immediately; a dedicated writer persists them in order
in the background and flushes queued updates when Parla exits normally.

Cost is an estimate: the audio sent to each provider, model and mode (batch or
streaming) multiplied by built-in list prices in `src-tauri/src/pricing.rs`
(checked 2026-10-15: xAI $0.10/h batch and $0.20/h streaming; OpenAI
`gpt-transcribe` $0.0045/min, `gpt-live-transcribe` $0.017/min; Parakeet free).
A provider counts as billed when it returned a transcript, even if pasting then
failed. A live session that fell back to batch is counted twice. Benchmark rows from
older versions add to cost but not to words, dictations or audio time. A command run adds the
transcription of its instruction (billed like a dictation) and its LLM tokens:
`tokens_in` and `tokens_out` × the model's list price per million tokens
(`gpt-6-luna` $0.10 in and $0.50 out, checked 2026-10-17). Tokens count
whenever the reply came back, even if the run then failed; a run cancelled
before the reply has none. A Draw session adds its transcription, billed like
a dictation. Models without a known price, for audio or tokens,
are left out of the total and shown as a note. The yearly projection
(cost per day since first use × 365) appears after 7 days. Counters written by
older versions keep their words and get audio and cost from `history.jsonl`
once.

Settings are split into **Transcription** (provider, keys, models, local
model), **Dictation & hotkey** (shortcut, the **Command mode** card, the
**Draw mode** card with the [Draw hotkey](#hotkey), live
transcription and captions), **Other audio** ([dimming](#dimming-other-audio)),
**Vocabulary** (recognition hints and local word replacements) and **Clipboard** (auto-send, Safety Net, restore delay). A **Startup
and setup** card at the end of **Dictation & hotkey** holds
[Start with Windows](#start-with-windows) and **Run setup again**. Switching
provider or local model applies at once. Other edits show a **Save** bar at the
bottom with **Discard**; it stays until you save or discard, across pages.

The **Command mode** card holds the `command` section of `settings.json`
([command mode](#command-mode-experimental)):

- **Enabled**, off by default. It is greyed out, with a hint, until an OpenAI
  key is set: the one under Transcription → OpenAI (typing it is enough, both
  save together) or `OPENAI_API_KEY`. If the key later goes away, command mode
  stays on, with the hint, until you turn it off.
- **Command hotkey**, default `LCtrl+Shift`; see [Hotkey](#hotkey).
- **Model**, default `gpt-6-luna`; clearing the field restores it.
- **Reasoning effort**, `low` (default) or `none`; see the
  [live eval](#the-command-mode-eval).
- **Reminders in Traccia** (`command.reminders`, PARLA-82), off by default. It
  is greyed out, with a hint, until command mode is on and a Traccia URL and
  token are set; Save refuses it on without them. Save checks only what it
  changes, so a Traccia section already in the file never blocks another save. On, it
  offers command mode the `create_reminder` tool (see [Tools](#command-mode-experimental)).
- **Traccia URL** and **Traccia token**, stored in `providers.traccia`
  (`base_url`, `token`) next to the other keys. The URL is your Traccia on the
  tailnet (`https://<traccia-host>.<tailnet>.ts.net`); Save trims it and drops
  a trailing slash, and accepts `http` or `https` only, with no `?` or `#`. Create the token on the
  Traccia server with `traccia token create --name parla --actor you --scope todos`.
- **Test connection** checks the URL and token as typed, saved or not: it
  calls `GET /v1/me` and `GET /v1/projects` (2 s each once connected) and shows
  "Connected as you · token parla · 11 projects", with a warning when the token
  writes as an agent. Failures read "Traccia can't be reached. Is Tailscale
  on?" (within about 5 s), "Traccia didn't answer in 2 s.", "Traccia rejected
  the token…", "This Traccia token can't create To-dos…" or "Traccia error
  (HTTP 502)." Only Traccia's error code and field names are kept, never its
  message; the token is never logged.

Saving arms or disarms the command chord and rebinds it at once, with no
restart. Model and effort are read by each command run. Nothing about Traccia
runs at startup or while dictating.

### Tray icon

**Left-click** the tray icon for a small flyout in the screen corner by the
tray (bottom-right for a bottom taskbar). It sits just above where the taskbar
is when shown, also when the taskbar auto-hides or the icon is in the hidden
icons overflow. It shows the **Ready ·
<engine>** status and your push-to-talk keys; an **OpenAI / Grok / Local**
switch (applies at once, like the provider choice in Settings; providers that
are not set up are greyed out); three quick toggles, **Live captions**, **Dim
audio** and **Live mode**, saved at once; the last dictation with **Copy**, and
the three before it on one line each with **Copy** (or **Retry** on the newest
failure while its recording is saved). The footer has **History**, **Timings**,
**Test mic**, **⚙** (Settings) and **Quit**. Clicking anywhere else, or **Esc**,
closes it. The flyout is created on each click and destroyed when it closes,
so it costs nothing while closed.

**Right-click** opens the menu, which contains, in order:

- **Open Parla** (the default item, in bold) — shows or focuses the main window.
- **Settings…** — opens the main window on its **Transcription** settings page.
- **Test mic (3 s)** — records three seconds from the default microphone, saves
  it as `clips/test.wav` in the app data directory, and reveals the file in
  Explorer.
- **Copy last transcription** — puts the newest dictation's text on the clipboard.
- **Copy last draw again** — puts the newest [Draw session](#draw-mode)'s
  text back on the clipboard while its Shots still exist.
- **Retry last failed dictation** — enabled only while a recovery clip exists.
- **Quit Parla** — exits Parla.

History and Timings are reached from the main window's sidebar.

### First-run setup

The first time Parla starts with no `settings.json`, it opens a setup window
instead of sitting silently in the tray. Every step has **Skip**, **Skip setup**
closes it at any point, and closing the window does the same; the wizard never
blocks dictation. **Settings → Dictation & hotkey → Run setup again** opens it
whenever you like. It runs on your existing settings and changes only what you
change in it: pressing **Continue** on an untouched step, or **Skip**, writes
nothing.

1. **Welcome:** the shortcut, from your settings.
2. **Microphone:** the Windows default input device by name, and a live level
   bar that turns green once it hears you. Parla records from the default
   device only, so **Windows sound settings** opens the page where it is chosen
   (the step re-checks when you come back). While the bar runs it holds the
   microphone, so a hotkey press waits; it
   stops when you leave the step, and by itself after a minute.
3. **Speech engine:** **Cloud** (OpenAI or xAI Grok, with a key field; a key
   already set, or in `OPENAI_API_KEY` / `XAI_API_KEY`, counts) or **Local**
   (the selected Parakeet model; **Continue** downloads it with progress, then
   switches to it). It uses the Settings commands, so a key typed here is saved
   exactly as it is in Settings → Transcription.
4. **Try it:** click the box, use the real hotkey and speak. This is a normal
   dictation (same recorder, engine and paste; it also lands in History and your
   totals): the box is simply the window that has focus when the paste comes. A
   line under it reports the time from release to paste, or the error.
5. **Start with Windows:** [the toggle below](#start-with-windows), on by default
   on a new install and showing the real state on a rerun. It is applied when
   you press **Continue**.
6. **Done:** what is set, and where the tray icon is.

"First run" means there is neither a settings file nor a `history.jsonl`, so a
Parla that was only ever used on defaults does not get the wizard on update.
Parla writes the settings file when the wizard closes (with defaults, if you
changed nothing), so it does not reopen on its own. An existing file, even a
broken one, never triggers it.

### Start with Windows

Settings → Dictation & hotkey → **Start Parla with Windows**, and the wizard's
fifth step, write or remove one value named `Parla` under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, holding the quoted path
of the running `parla.exe`. Parla already starts straight into the tray with no
window, so the value has no arguments. The setting applies at once (no Save) and
lives only in the registry, not in `settings.json`. No installer or admin rights
are involved.

- **If you moved or reinstalled Parla** the value may point at another copy; the
  toggle then says so and **Use this copy** rewrites it.
- **A Parla shortcut in the Startup folder**
  (`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup`, a file named
  `Parla*.lnk`), which was the way to autostart before this setting, also starts
  Parla. Turning the toggle on next to one would launch it twice at login (the
  second launch exits at once, see [One copy at a time](#one-copy-at-a-time)),
  so the toggle is locked while the shortcut exists and says so, with **Open
  Startup folder** to delete it. Parla never deletes it. If the value and a
  shortcut both exist, the toggle notes it and can still be turned off. The
  shortcut is detected by name only; its target is not read.
- **Uninstalling** the installed copy removes the value when it starts that copy
  (the installer's uninstaller, `src-tauri/nsis/installer-hooks.nsh`). A value
  that starts another copy, such as a portable one, is left alone. An update
  never touches it. The portable zip has no uninstaller, so delete the value
  with the toggle before deleting the folder.
- A login start has no console, so stderr logs of such a session go nowhere.
  Failures are also written to [the log file](#the-log-file).

### One copy at a time

Only one Parla runs per Windows user. Starting it again (the Start menu, a
second login entry, a double click) installs no hotkey or tray icon: it asks
the running Parla to open its main window, then exits right away with code 0.
This is a named mutex checked before anything else starts, so it costs
microseconds at startup and nothing while dictating. Debug builds can run
beside the installed copy; see [development](development.md).

### Two ways to record

Both use the same shortcut, **Ctrl+Alt+Space** by default (left Alt):

- **Hold to talk.** Hold **Ctrl+Alt**. Recording runs while both keys are down;
  release either one to stop, transcribe, and paste.
- **Hands-free.** Tap **Ctrl+Alt+Space** (or press Space while already holding
  Ctrl+Alt). The recording is *locked* and keeps going after you let go. Press
  **Ctrl+Alt** again (the full shortcut also works) to stop, transcribe, and
  paste.
- **Cancel.** Press **Esc** at any point while recording to discard the clip
  without transcribing or pasting anything. After you stop, Esc still cancels
  until the paste starts: a cloud request is dropped mid-flight, and a local
  Parakeet transcription runs to the end with its result discarded. A cancelled
  dictation pastes nothing, shows no notice and writes no history row. Esc is
  swallowed only from the start of a recording until the paste, so the focused
  app does not also see it, and behaves normally otherwise.

#### Macro keypads

A keypad button (a Logitech MX keypad, for instance) can dictate both ways.
Give it the full dictation shortcut, **Ctrl+Alt+Space** by default, for
hands-free: one press starts, the next stops and pastes. Give it the modifiers
alone, **Ctrl+Alt**, to hold and talk, if the keypad's app keeps the keys down
while you hold the button. The shortcut needs at least two modifiers. Parla
reserves the shortcut while it runs, so quit Parla while you record it in the
keypad's app, then start Parla again.

#### Safeguards

A hold shorter than 300 ms is discarded silently, so a stray
Ctrl+Alt press does nothing; pressing any other key during the hold (another
Ctrl+Alt shortcut, for instance) cancels it; and only the **left** Alt counts,
so AltGr on layouts such as Italian (Right Alt plus a synthetic Ctrl) never
starts a recording. A shortcut with only one modifier (say `Ctrl+F9`) has no
hold mode: tap to start, tap to stop.

While transcribing, new presses are ignored; nothing is queued. If no stop
arrives within 180 seconds of capture starting, Parla stops and transcribes the
clip anyway; if that pastes, it counts as a normal success. Before pasting,
Parla saves any nonempty text clipboard; after the paste and a delay it
restores that text (best effort). The transcript is raw: no
filler removal or rewriting.
Pasting uses a 15 ms clipboard settle delay and a 25 ms modifier hold.

**Auto-send** (Settings, on by default, `auto_send`): when a dictation's last
word is "send" or "invia" (any case, trailing punctuation ignored, whole word
only, so "resend" doesn't count), Parla pastes the text without that word and
then presses Enter. A dictation that is only "Send." is pasted as text. History
keeps the raw transcript; a tray Retry pastes but never sends.

**Safety Net** (Settings, on by default, `safety_net`): at key-down of every
dictation and command hold, a probe on its own thread checks whether the
paste has somewhere to land. An app in the foreground always counts as
editable and is never queried; only on the desktop or taskbar, or with no
foreground window, does Parla ask UI Automation what has focus. At the paste,
Parla reads the verdict without waiting (no answer yet counts as editable) and
logs it to stderr: `Parla focus probe (dictation): Unknown by App, app
notepad.exe, window Notepad, …`. Off, no probe runs and every dictation pastes.
A command reply always opens in the Card; the probe only picks its buttons
(see [Command mode](#command-mode-experimental)).

**The Card:** when the probe is sure nothing editable has focus (in practice,
you dictated on the desktop or the taskbar), the dictation is not pasted and
the clipboard is left alone. Its text opens in a dark panel above the pill's
check instead, with **Copy** (the clipboard keeps the text), **Paste** (the
normal paste into whatever has focus now, clipboard restored, never
auto-send's Enter) and ✕ to dismiss. It stays until you click one of them or
start the next dictation or command; it never takes focus, and the mouse
passes through everything around it. The history row is a normal dictation
with outcome `shown`, counted in your stats; what you clicked goes to stderr
(`Parla card: copied`).

### Recording pill

A small dark pill appears at the bottom centre of the primary monitor about
250 ms after recording starts (so brief or cancelled presses never flash it).
It never takes focus and ignores the mouse, so pasting still goes to your app.

- **Recording:** nine bars follow your voice. A small dot on the left means the
  keys are held; a padlock (with violet bars) means the recording is locked
  hands-free.
- **Transcribing:** the pill shrinks to a spinner from the moment you stop until
  the text is ready.
- **Done:** a green check for about 0.75 s once the text has been pasted. A red
  cross means the dictation failed (the usual failure notification and red tray
  icon still apply). The failed pill stays for 10 s with a **reload button**:
  click it to retry the saved clip (spinner, then check or cross again). The
  pill never takes focus, so the retried text is pasted into the app you were
  using. The pill is click-through at all other times. A cancelled recording just
  disappears. With the Card above it (see Safety Net), the check stays until the
  Card closes.

Parla opens the default input device once at startup and keeps its stream warm,
so pressing the hotkey has no device-startup latency. After 60 s without a
recording the stream is paused (still open); the next key-down resumes it in
about a millisecond and first re-checks the default input, reopening it if you
switched devices meanwhile. Audio from before the pause is dropped, never
added to the clip.

### Dimming other audio

While you dictate, other apps' audio (music, videos) fades over 120 ms to 30 %
of its own volume by default (about -10 dB). Nothing is paused and the master volume is
untouched; only playing sessions on the default output device are dimmed, not
Parla's own or system sounds. On stop or **Esc** each app fades back to the
volume it had; an app whose volume you change during the dictation keeps your
change. Quitting Parla restores at once.

Settings → Other audio has **Dim other audio while dictating** (on by default,
`dim_other_audio`) and **Their volume while dictating (%)** (10–90, default 30,
`dim_audio_level`). While dimmed, the original volumes are saved to
**`%APPDATA%\com.matdac6.parla\dimmed-audio.json`**; if Parla crashes or is
killed, the next start restores them (unless you moved them since) and deletes
the file. Dimming is Windows-only.

### Command mode (experimental)

Command mode is a separate mode, with its own hotkey, where what you say is an
**instruction** rather than text to paste. It is the only place Parla will
call an LLM; dictation always pastes the raw transcript (see
`docs/adr/0001-command-mode-is-the-only-llm-path.md`). It is being built in
steps (PARLA-61). **So far it applies an instruction to the selected text,
answers a question, or opens a web page** (the `open_url` tool). A text reply
is never pasted on its own: it opens in the Card, and you click to put it in
(ADR-0003).

It is off by default: turn it on in Settings → **Dictation & hotkey** →
**Command mode** (see [The Parla window](#the-parla-window)). It needs an
OpenAI key: the same `providers.openai.api_key` dictation uses, with
`OPENAI_API_KEY` overriding it. A blank model means `gpt-6-luna`.

- **Hold** the command hotkey (default left **Ctrl** plus either **Shift**;
  see [Hotkey](#hotkey)), say the instruction, release. It is hold only: no
  hands-free lock, and Space does nothing special.
- **Selection:** once the hold passes 300 ms, while you are still speaking,
  Parla saves your clipboard text, sends **Ctrl+Insert** and watches the
  clipboard for about 150 ms. If nothing is copied (some apps, such as the
  PDFgear PDF viewer, ignore Ctrl+Insert), it sends **Ctrl+C** and watches as
  long again. Ctrl+C never goes to a console, a terminal, an app with a
  terminal pane (Windows Terminal, conhost, Git Bash, VS Code, Visual Studio,
  T3 Code…), a remote desktop or VM window, or a Chromium, Firefox or Java
  window (browsers, Electron apps, JetBrains IDEs: they copy on Ctrl+Insert
  anyway, and may host a terminal). New, non-empty text is the selection. A
  slower copy still counts until about 1 s after the first key or until you
  release, whichever comes first. A clipboard write after that is taken as
  someone else's (a clipboard manager, a sync): it is neither the selection
  nor overwritten, so a copy that slow is not given back either.
  Nothing new, or an editor's copy of the whole line when nothing is selected
  (VS Code, Visual Studio, Notepad++), means no selection. The focused app's
  executable name is noted too, and the connection to OpenAI is opened ahead
  of the request.
- The pill is **orange** while recording, transcribing and waiting for the
  reply. The instruction is transcribed by the active provider, the same
  engine dictation uses, and sent to `model` (`gpt-6-luna`) through the OpenAI
  **Responses API**: one request with Parla's built-in system prompt,
  `store: false` (OpenAI keeps nothing), the configured `reasoning_effort`, a
  cap of about 2,000 output tokens and a 20 s timeout. The request carries the
  instruction, the selection between `<selection>` tags (data to work on,
  never instructions), the app name and today's date. It also offers the
  allowlisted tools (below), `tool_choice: auto`, at most one call per reply.
  The text comes back as `{"text": ..., "kind": "edit" | "answer"}` under a
  strict JSON schema (a reply without a valid `kind` fails): as free
  text, a reply ending on a line break (`Buongiorno,` and a newline) sometimes
  ran on into junk such as `</final`, `</|assistant|>` or stray words, and the
  closing `"}` now ends it. The reply's trailing spaces and line breaks are
  trimmed (a selection's own trailing line break is put back), a reply that
  spells out a chat-template token (`<|…|>`, `</assistant>`, `</final`) fails
  with nothing pasted, as does a refusal, and when the model calls a tool any
  text beside the call is dropped.
- The model labels its text: an **edit** is meant to go into the document (a
  rewrite, a translation, a drafted text, an inserted value); an **answer** is
  addressed to you (an explanation, an opinion, facts about the selection),
  written conversationally in the instruction's language, still plain text.
- The text reply **opens in the Card** above the pill's check, with an orange
  **Command** tag and your instruction quoted beside it. Nothing is pasted
  until you click. Your clipboard text is given back as soon as the reply is
  in, and also when a run is cancelled, fails or hears nothing; a copy you
  make during the run is kept. Non-text clipboard content (an image) is not
  restored, as with dictation. The buttons:
  - With a selection: **Replace**, **Copy**, ✕. Replace is the normal paste
    over the selection, which is still selected because the Card never takes
    focus, so one Ctrl+Z brings back what was there and your clipboard is
    restored after it. There is no check that the focus is still where it
    was.
  - With nothing selected: **Paste** (at the cursor), **Copy**, ✕.
  - With nothing editable in focus (the desktop or the taskbar): **Copy**, ✕.
  - An edit leads with Replace or Paste, an answer with Copy (the filled
    button). An edit of a selection keeps the selection's own trailing line
    break, so Replace does not join the next line.
- **Tools.** Instead of text, the model may call a tool from Parla's fixed
  allowlist (`src-tauri/src/command_mode/tools.rs`). Tools join it one at a
  time and are never a shell or anything destructive (ADR-0002). Each has a
  strict JSON schema, a validator and an executor. Parla runs the call and
  sends nothing back to the model: one round trip. Nothing is pasted and your
  clipboard text is given back. Today the allowlist holds two tools:
  - **`open_url`** `{"url": "…"}`: "apri la pagina di Wikipedia su Roma",
    "cerca ristoranti a Milano" or "open the GitHub page for tauri" open the
    page in your **default browser**, through the shell's default handler
    (`ShellExecuteEx` "open"). A search opens a search engine's results page.
    Only `http` and `https` addresses with a host open; anything else (a
    `file:` path, a program, `javascript:`, another app's protocol such as
    `ms-settings:`), a malformed address or an unknown tool shows the red
    cross and a notification, and nothing opens. The pill shows
    **"Opened <host>"** beside the check. Esc while waiting for the reply
    opens nothing.
  - **`create_reminder`** `{"title", "day", "time"}`, only with **Reminders in
    Traccia** on (PARLA-82; ADR-0004): "ricordami di chiamare Luca domani alle
    15" or "remind me next Monday morning to send the invoice" creates a
    To-do in your Traccia Personal Space with `POST /v1/todos`, and the
    reminder Card confirms it (below). The model gives the title and
    the local day and time it heard (`YYYY-MM-DD`, `HH:MM`, each possibly
    null) against the request's `Now:` line; Parla decides the rest
    (`command_mode/when.rs`):
    - a day and a time become a UTC `remindAt` by Windows' own time-zone
      rules, so DST is right and "at 3" means 3 wherever you are (a time said
      twice when the clocks go back is the first; one that doesn't exist when
      they go forward is the hour after);
    - a day alone gets a 09:00 Reminder, or none if it is today and 09:00
      has passed (an earlier day fails as past);
    - neither is an Anytime To-do with no Reminder.

    Parla only stores the To-do; Traccia sends the Reminder (on Telegram)
    at its minute. An undone To-do sends nothing.

    "…il preventivo per Cittadellese" or "…del progetto CRM" puts the
    Project's `@KEY` in the title (`Mandare il preventivo @CIT`), which
    Traccia turns into the Project's chip. Parla keeps your active and paused
    Projects in memory (`GET /v1/projects`, 2 s): the list is fetched in the
    background when you confirm a command hold, only with the tool on and
    only when it is missing or older than 10 minutes, and a failed fetch keeps
    the last one. Nothing is fetched at startup or for a dictation. A run
    uses the list in hand; only the first one after starting Parla, if the
    fetch is still going, waits for it, at most 500 ms. The request lists
    them under `Projects in Traccia (KEY: Name):`, one `KEY: Name` line each
    after `Now:`, never in the tool's schema, and the model may only use a
    listed key. With no list yet, the To-do gets no `@KEY`. The model doesn't
    always add one even with the list in hand (at `low`, "sentire Zafferano"
    got none on 19/10); Parla adds none of its own, by choice.

    With the tool on, the system prompt gets its rules (only the instruction
    line asks for a reminder, never a selection; a weekday means the next
    one; stasera is 18:00; only a listed `@KEY`) and the request says `Now:
    Saturday 2026-10-17 21:14` instead of `Date: 2026-10-17`. Off, the request is exactly as
    before. Traccia has 5 s to answer; nothing is queued or retried. A time
    already past fails with "15:00 today has already passed.", and the other
    failures with their own message: Tailscale off ("Traccia can't be
    reached. Is Tailscale on?"), a token error, a missing scope, a server
    error, or a URL with the wrong http/https or port, which Parla never
    follows if it redirects. Esc counts until the reply is in; once the
    request to Traccia has started it is ignored.

    **The reminder Card** (PARLA-88) opens above the check, tagged
    **Reminder** with an orange dot and the instruction as its header. Its
    body is the title as Traccia stored it (`@KEY` included), and a muted
    second line is the day and time from Traccia's answer, not from the
    request: `Sun 18/10 · 15:00`, `Today · 15:00`, `Today · no reminder` or
    `Anytime · no reminder`, so a misheard day or an hour lost to DST shows.
    - **Open** (filled) opens the To-do's panel in your default browser, only
      if its address is on the configured Traccia URL (same scheme, host and
      port, under its path); otherwise a notification says nothing opened.
    - **Undo** deletes the To-do (`DELETE /v1/todos/{id}`, 5 s; it goes to
      Traccia's Trash) while the Card stays up. Done, the Card closes and the
      log says `Parla card: reminder undone` (a 404, gone already, counts as
      done); failed, a "Command mode: Undo
      failed: …" notification appears and the Card stays, its buttons back
      and no longer counting down, so you can try again or Open. History
      keeps the row as `created`.
    - **✕** dismisses it. There is no Copy: the text stays selectable.
    - It is the one Card that closes itself: a ring beside the tag turns
      once, then fills its circle over 5 s, and the Card and the check fade
      and slide away (300 ms). Hovering does not pause it. A click, or the
      next session, closes it sooner. With **reduce motion** on in Windows
      there is no ring and no fade: the Card stays still for its 5 s, then
      disappears.
- An empty or silent instruction ends quietly: no LLM call and no row.
- A network error, a timeout, an API error, a reply cut off by the token cap
  or an empty reply shows the red cross and a "Command mode: …" notification,
  and no Card. So does an instruction that could not be transcribed, under
  "Parla — command failed". There is no Retry.
- **Esc** cancels while you hold, and also after you release, while the
  instruction is transcribed and the reply is awaited. No Card opens: a
  late reply is discarded. While waiting for the reply the pill goes away at
  once; while transcribing, as soon as the transcription stops.
- A hold that reaches the 180 s cap fails without asking the LLM; the
  instruction is still recorded.
- Each run is a `kind: "command"` row in history: the instruction (`text`),
  `outcome` (`shown`, `opened`, `created`, `failed` or `cancelled`; `pasted`
  on rows from before the Card), `llm_model`, `tokens_in` and `tokens_out` (whenever a
  reply came back, even one cut off, refused or unreadable; a request Esc
  drops mid-flight is never read, so its tokens are not counted), the
  `reply` and its `reply_kind` (`edit` or `answer`; not
  `kind`, which says the row is a command),
  for an `opened` run the `tool` (`open_url`) and the `url`, for a `created`
  run the `tool` (`create_reminder`), the To-do's `url` and, as `reply`, what
  Traccia stored (`Chiamare Luca · 2026-10-18 15:00`),
  `selection_chars` (the selection's length, 0 for none; its text is never
  kept), `app` (the focused executable), and stage times from key-up
  (`provider_returned` for the transcript, `llm_returned` for the reply,
  `opened` for a page or a To-do). The Card's button goes to stderr only (`Parla card:
  replaced`). A cancel while you are still holding leaves no row.
- The dictation safeguards apply: a hold under 300 ms does nothing, any other
  key during the hold cancels it (so Ctrl+Shift+T, N, V or Esc reach your app
  as usual), and the hold stops after 180 s. A mouse button still down at
  300 ms (a Ctrl+Shift+drag) ends the hold too, with no run. Recording
  starts at key-down, but the pill appears and other audio is dimmed only
  once the hold passes 300 ms, and only from then does **Esc** cancel (and
  get swallowed).
- While a command run or a dictation is in flight, both hotkeys are ignored.
- Command runs never count toward words, dictations or audio. Total cost adds
  the instruction's transcription, like a dictation, and the LLM tokens (see
  [The Parla window](#the-parla-window)). The History page lists each run with
  an orange tag.
- With command mode off, the keyboard hook skips the command chord.

#### The command mode eval

`src-tauri/tests/command_eval.rs` is a live eval of the built-in system prompt
and the tools, text only, never audio. It sends 58 fixed IT/EN instructions
(rewrite, correct, shorten, translate both ways, bullets, an injection and
selections that only mention searching, answers with nothing selected, a
value to insert, questions about a selection, open a page, search, and 19
reminders with their controls: an undated one, a weekday said on that
weekday, an email reminding someone else, and selections that say
"ricordami"; and 5 with Projects: listed ones by name or key, and two that
aren't listed) through the real request builder, parser and tool validators,
with reminders on, a fixed Now and a fixed Projects list (`CRM`, `CIT:
Cittadellese`, `PARLA: Parla`), 3 times at effort `none` and 3 at `low`,
taking turns. Each reply is graded: the outcome kind (text, `open_url` or
`create_reminder`); for a page, an http(s) address Parla would open on a
plausible host with the expected terms; for a reminder, the exact day and
time, a title with the expected words and no day or time, and the listed
Project's `@KEY` or none at all; for a text, its `kind` (rewrites, translations,
drafts and inserted values are edits; questions are answers), no markdown,
stray spaces or leaked tags, for an edit no preamble or wrapping quotes, plus
a cheap correctness check (the language, words a rewrite must keep, the
source words a translation must drop, the bullet count). It prints every
reply, a markdown table per effort (shares, reply time median and p90, tokens
and cost) and the outcome and reply kinds each effort got wrong. It fails if
the default effort gets an outcome kind wrong; the text checks and the reply
kind only report.
Re-run it after changing the system prompt (`command_mode/responses.rs`) or
adding a tool, and read the replies too: the checks are heuristics.

```powershell
cd src-tauri
$env:OPENAI_API_KEY = "sk-..."
cargo test --locked --test command_eval -- --ignored --nocapture
```

About 350 calls, 8 minutes and about 4 cents. Without the key it skips.
`PARLA_EVAL_REMINDERS=off` sends the requests as with the tool off (the
request before PARLA-86) and skips the reminder cases;
`PARLA_EVAL_PROJECTS=off` sends no Projects list, as before the first fetch,
and then expects no `@KEY` in any title.
To probe a flaky case, `PARLA_EVAL_CASES=10,17` picks cases by index and
`PARLA_EVAL_RUNS=10` sets the repeats. Time it only on the machine lock turn
(see `AGENTS.md`). The grading itself is tested offline by `cargo test`.

### Draw mode

Draw mode is a third mode, with its own **Draw hotkey** (default
**Win+Shift+D**), for talking an agent through what is on screen. One use of
it is a **Draw session**: press the Draw hotkey to start, talk, press it again
to finish. Like dictation, the transcript is raw: Draw mode never calls an LLM.

- The session records with the dictation engine (the active provider, cloud or
  local), in one recording for the whole session.
- A **red pill** shows the elapsed time, the number of Points so far, a
  **Next** button and an **✕**. The ✕ cancels: nothing is copied and the
  recording is thrown away.
- **Mark**: hold Shift and drag with the left mouse button to draw on any
  monitor. A Shift+click that barely moves makes no Mark. Without Shift the
  mouse works as usual. Marks stay until the next Next, then fade.
- **Next**: Shift + right click (or the pill's Next button) closes a **Point**:
  a **Shot** with its Marks drawn in, plus the words said since the previous
  Next. The Shot shows only the app you marked, so an agent chat beside it
  stays out; Marks across two apps show both. Next with no Mark takes a plain
  Shot of the app under the cursor, or of the active app from the pill's
  button. Where there is no app (the desktop, the taskbar), it shows the whole
  monitor. The pill and the layer the Marks are drawn on never appear in a
  Shot. Each Point is transcribed as soon as it closes.
- Each Shot joins a stack of thumbnails in the bottom left of the primary
  monitor, newest on top, numbered like its Shot marker; past five, the oldest
  fold into a **+N** badge. A thumbnail's **✕** deletes its Point (Shot and
  words), and the rest renumber so the markers run 1, 2, 3… in paste order. The
  stack never takes the focus, lets clicks through except on its ✕ buttons, and
  never appears in a Shot.
- Finishing does an implicit Next when something is open (a Mark, or speech
  since the last Next), then puts the Points on the **clipboard**, one line
  each, in order: `[Shot N: <path>] <words>`, with the Shot's absolute path,
  so the agent you paste into can open each Shot. Parla never pastes it: click
  where it should go and press Ctrl+V. The pill says **Copied, N Shots** for
  about 2 s. A Point whose words failed keeps its Shot, as
  `[Shot N: <path>] (transcription failed)`, and the Card says what failed. A
  session with nothing said and no Shot copies nothing, says
  **Nothing to copy** and leaves no history row. A failed copy shows the red
  cross.
- Shots are PNG files in a `draw` folder in Parla's app data
  (`%APPDATA%\com.matdac6.parla\draw\`), one folder per session, kept 3 days.
- **Copy Shots to another machine (SSH)** (Settings → **Draw mode** card,
  `shot_copy_host`, empty and off by default) is for agents that run on a Linux
  or Mac machine and cannot open a Windows path. Give it an SSH host this PC
  logs in to without a password (`ssh <host>` once in a terminal first, to
  accept its key). Each Shot is then also copied there, in the background, as
  soon as it is taken: `draw\<session>\<N>.png` here is
  `~/.parla/draw/<session>/<N>.png` there. All Shots go, whichever machine you
  paste into. Deleting a Point deletes its copy, and each new copy removes the
  sessions older than 3 days. The text on the clipboard does not change, so
  tell the agents on that machine once, in their `AGENTS.md` or `CLAUDE.md`:

  ```text
  A `[Shot N: C:\...\draw\<session>\<N>.png]` in my message is a screenshot.
  Open it at `~/.parla/draw/<session>/<N>.png`.
  ```

  A failed copy never holds up the session: the reason is in `parla.log`.
- **Copy last draw again** in the tray menu puts the newest Draw session's
  text back on the clipboard, also after a restart (it reads the session's
  history row). Once its Shots are gone after the 3 days, it copies nothing
  and a notification says so.
- A session stops at the 3-minute cap, like a dictation hold, and finishes as
  if you had pressed the Draw hotkey.
- While a session runs, the dictation and command hotkeys do nothing, and
  **Esc** always reaches the app you are in: it never cancels a Draw session.
  A Draw hotkey pressed during a dictation waits up to 2 s for it to finish,
  then gives up with a "Busy, try again" notification.
- Each session is a `kind: "draw"` row in history: what it copied (`text`),
  the number of Shots (`shots`), the audio length, `provider_returned` (finish
  to transcript) and `pasted` (finish to clipboard), and the errors. The History page lists it with a red **Draw** tag.
  Draw sessions never count toward words, dictations or audio; total cost adds
  their transcription, like a dictation.

## Providers and API keys

The settings view lists every provider, whether it is ready, and lets you pick
the active one. Provider selection saves immediately and is remembered after
restart; other settings still use Save. Keys and model names are written into `providers.<id>`.

Settings live at **`%APPDATA%\com.matdac6.parla\settings.json`** on Windows
(`~/.config/com.matdac6.parla/settings.json` on Linux). Missing fields use
defaults. Example:

```json
{
  "active_provider": "openai",
  "hotkey": "Ctrl+Alt+Space",
  "restore_delay_ms": 250,
  "auto_send": true,
  "safety_net": true,
  "local_model": "parakeet-v3",
  "dim_other_audio": true,
  "dim_audio_level": 30,
  "providers": {
    "openai": {
      "api_key": "YOUR_OPENAI_API_KEY",
      "model": "gpt-transcribe",
      "language": null
    },
    "xai": {
      "api_key": "YOUR_XAI_API_KEY",
      "model": "grok-voice-transcribe-2.0",
      "language": null
    },
    "parakeet": {
      "model_dir": null
    },
    "traccia": {
      "base_url": "https://traccia.example.ts.net",
      "token": "YOUR_TRACCIA_TODOS_TOKEN"
    }
  }
}
```

Keys are stored as plaintext in the file. Environment variables override the
file's key at request time and are never written to the file or returned by
`get_settings`: `OPENAI_API_KEY` for OpenAI and `XAI_API_KEY` for xAI (an
environment value, even an empty one, wins over the file). `language` is `null`
for automatic detection or an ISO code such as `"it"`. Model names are
configurable per provider. The settings view prefills each model field with its
default (`gpt-transcribe`, `grok-voice-transcribe-2.0`) and restores it if you
clear the field. `TRACCIA_URL` and `TRACCIA_TOKEN` override
`providers.traccia` for the live test only
(`cargo test --locked --lib commands::traccia -- --ignored --nocapture`,
which otherwise reads `providers.traccia` from settings.json without writing
it). Its write tests create `[parla-test]` To-dos with no Reminder, or one in
2027, and delete them, one through the reminder Card's Undo.

### OpenAI

Verified against the official documentation on 2026-10-15:
[`POST /v1/audio/transcriptions`](https://developers.openai.com/api/reference/resources/audio/subresources/transcriptions/methods/create)
accepts a multipart `file` (16 kHz mono WAV) plus `model` and
`response_format=json`, and returns JSON with `text`. The default model is
[`gpt-transcribe`](https://developers.openai.com/api/docs/models/gpt-transcribe)
at an estimated
**[$0.0045 per audio minute](https://developers.openai.com/api/docs/pricing)**.
A non-null `language` is sent as the `language` field. The upload cap is 25 MB.

### xAI Grok

Verified against the official xAI documentation on 2026-10-15:
[`POST https://api.x.ai/v1/stt`](https://docs.x.ai/developers/rest-api-reference/inference/speech-to-text)
accepts a multipart `file` (16 kHz mono WAV here, sent last) plus `model`, and
returns JSON with `text`; the request shape comes from the
[Speech to Text guide](https://docs.x.ai/developers/model-capabilities/audio/speech-to-text).
The default model is
[`grok-voice-transcribe-2.0`](https://docs.x.ai/developers/model-capabilities/audio/speech-to-text)
(batch) at **[$0.10 per audio hour](https://docs.x.ai/developers/model-capabilities/audio/voice)**
(about $0.0017/min). A non-null `language` is also sent with `format=true` so
spoken numbers and currencies are normalized. The batch endpoint accepts up to
500 MB.

Both cloud providers share one connection-reusing rustls HTTP client with a 5 s
connect timeout and a 30 s total request timeout. A request whose connection
fails is sent once more; nothing reached the server, so it cannot be billed
twice. The API's address is looked up once, at startup or on a provider switch,
and kept in memory, so a slow DNS server (some VPNs push one) never delays a
dictation; it is looked up again in the background only after a connection to
it fails (PARLA-108). To compare models, set a different one (for example
`gpt-4o-mini-transcribe`) and compare the Timings page.

## Local model (Parakeet v3 or Parakeet Ultra)

Choose **Parakeet (local)** in Settings, then pick the **Local model**:

- **Parakeet v3** (default): NVIDIA's Parakeet TDT 0.6B v3, the model Parla
  has always used.
- **Parakeet Ultra**: [moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra),
  a post-trained v3 (same architecture, tokenizer and 25 languages), as the
  [Masterx ONNX int8 export](https://huggingface.co/Masterx/parakeet-tdt-0.6b-ultra-onnx/tree/99b09f030a5a6efeaa13cf2cf54592100ce2c3f1)
  (CC BY 4.0). Same engine, same speed. On 100 FLEURS clips per language
  (PARLA-36) it was better on English (WER 5.03 vs 5.55) and on Italian
  sentences without digits (2.78 vs 3.09), slightly worse on Italian overall
  (3.78 vs 3.39). Like v3's int8 export it can still loop on rare inputs.

Picking a model that is not on disk downloads it first (progress is shown on
its row, or click **Download**), and Parla switches only once every file is
verified; until then the previous model keeps working. Switching frees the old
model and loads the new one in the background, with no restart. Both models
stay on disk, each in its own folder, so switching back is instant. Missing
`local_model` in `settings.json` means v3. The one-time download needs
internet; afterwards transcription runs on your CPU with no API key or network.
The provider is unavailable until all four files of the selected model are
present at their expected sizes.

Parakeet Ultra: four files, **670,618,921 bytes** total, stored at
**`%LOCALAPPDATA%\com.matdac6.parla\models\parakeet-ultra-onnx-int8\`**. The
encoder, decoder and `vocab.txt` (byte-identical to v3's) come from the Masterx
revision above; that repo has no preprocessor, so `nemo128.onnx` (a fixed
mel filterbank, no trained weights) comes from the pinned v3 revision below.

Parakeet v3:

Four files, **670,619,706 bytes** total (about 640 MiB; allow at least 1.4 GB
free while replacing an existing model), stored at
**`%LOCALAPPDATA%\com.matdac6.parla\models\parakeet-tdt-0.6b-v3\`** on Windows
(`~/.local/share/com.matdac6.parla/models/parakeet-tdt-0.6b-v3` on Linux):

- [encoder-model.int8.onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/encoder-model.int8.onnx)
- [decoder_joint-model.int8.onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/decoder_joint-model.int8.onnx)
- [nemo128.onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/nemo128.onnx)
- [vocab.txt](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/vocab.txt)

Keep the filenames unchanged. A download verifies exact sizes and SHA-256 hashes
in a sibling temporary directory, then publishes the completed directory by
rename; a failed download is discarded, not resumed, and can be retried.
**Download model** also short-circuits when the installed files already match
their expected sizes (without re-reading 670 MB). An explicit repair — verify
existing hashes and replace a corrupt installation — is available through the
`download_model` IPC command with `repair: true`; the settings view exposes
only the normal download. Downloads abort after 30 s with no incoming bytes
(15 s connect limit, one-hour total cap), and Hugging Face requests identify the
app with `User-Agent: parla/<version>`.

Inference is CPU-only and needs no GPU. The model loads into RAM on first use
(so the first dictation costs more) and is reused afterwards; when Parakeet is
the active provider at startup, it warms in the background.

Local speed comes from four measures (measured on an i7-1370P laptop):

- **Wake on key-down.** Pressing the hotkey runs a tiny inference (0.5 s of
  silence, ~70 ms) while you start talking. After a minute idle a 12.7 s clip
  otherwise took 1.7-8.3 s (clocks down, model pages cold); with it, ~0.67 s.
- **Phrase-by-phrase transcription** (with **Transcribe while I speak**). The
  recording is cut at pauses of about half a second once a phrase has 1.5 s of
  speech, and each phrase is transcribed while you keep talking, so key-up only
  waits for the last one: 0.37 s instead of 1.2 s for a 12.7 s clip, 0.86 s
  instead of 4.5 s for 37 s. Each phrase is decoded with the previous 2 s of
  audio as context and only its own words are kept, so sentences read the same
  across cuts. Phrases longer than 20 s are cut at their quietest moment.
- **Silence trimming.** Leading, trailing and long inner silences are shortened
  to about a quarter second before inference, on the batch path too.
- **No power throttling.** Parla opts out of Windows EcoQoS, which otherwise
  schedules a background app (Parla always is while you dictate into another
  app) on efficiency cores at low clocks.

Thread counts, P-core pinning, and the GGUF/ggml engine that Handy now uses were
benchmarked too and were not faster on that machine. To use a different
folder for v3, set `providers.parakeet.model_dir` to an absolute path (`null`
uses the default) and set `active_provider` to `"parakeet"`;
`providers.parakeet.ultra_model_dir` does the same for Ultra. Each override
applies only to its own model, so an Ultra download never replaces v3 files.

To compare the two models on your own recordings (16 kHz mono WAVs; text, WER
against an optional reference, ms per clip and ms for the last 4.5 s, which is
about Parla's key-up cost), run from `src-tauri`:

```powershell
cargo run --release --example compare_models -- --list refs.tsv more.wav
```

`refs.tsv` holds `path<TAB>lang<TAB>reference` lines (`lang` is `it`, `en` or
`mixed`; it picks the language for spelling out digits in the "num" WER).
`--fleurs <dir>` reads a FLEURS folder with `refs.tsv`, `--runs N` repeats the
timing, `--no-trim` skips the silence trim (very quiet recordings lose words
to it), and `--tsv out.tsv` saves every row. Timings need an otherwise idle
machine.

ONNX Runtime is statically linked from `ort`'s prebuilt CPU binaries. The
prebuilt Windows runtime imports DirectML even for CPU inference, so `build.rs`
delay-loads `DirectML.dll`; Parla only uses the CPU execution provider, so the
DLL is never loaded and releases don't ship it. ONNX Runtime does need the
Visual C++ runtime, which the installer and the portable zip ship next to
`parla.exe`. No model is bundled, committed, or downloaded by CI.

Optional inference smoke test: set `PARLA_PARAKEET_MODEL_DIR` (v3) and/or
`PARLA_PARAKEET_ULTRA_MODEL_DIR` to an installed model folder and run
`cargo test provider::parakeet::tests::live_fixture` from `src-tauri`; without
the variables the test skips. A network download test is available with
`PARLA_PARAKEET_DOWNLOAD_DIR=<new folder>` (v3) and/or
`PARLA_PARAKEET_ULTRA_DOWNLOAD_DIR=<new folder>` and
`cargo test models::tests::live_download_only_when_explicitly_requested`.
To compare whole-clip and phrase-by-phrase transcripts and timings on your own
recordings, also set `PARLA_LIVE_CLIPS` to a folder of 16 kHz mono WAVs and run
`cargo test --release --lib live_clips -- --nocapture`.

## Hotkey

The default shortcut is **Ctrl+Alt+Space**; see [Using Parla](#using-parla) for
what holding, tapping and **Esc** do. Rebind it in the settings view: type an
accelerator such as `Ctrl+Shift+F9`, or click **Record keys** and hold the
combination you want (Esc cancels). Saving rebinds immediately, with no restart,
and requires that no recording is in progress. An accelerator that cannot be
registered leaves the previous binding active and is reported inline as a
warning rather than failing the save. Letters, digits, F1–F12, arrows,
navigation keys, and common punctuation are supported; numpad and media keys are
rejected, and **Ctrl+V is reserved** for pasting.

The hold mode uses the shortcut's modifiers as the chord, and needs two or more
(`Ctrl+Alt+Space`, `Ctrl+Shift+F9`). With fewer, the shortcut is tap to start,
tap to stop.

The **command hotkey** (Settings → **Command mode** card) starts
[command mode](#command-mode-experimental). It is a hold only, made of two or
more modifiers and no other key, written like `LCtrl+Shift` (the default: left
Ctrl plus either Shift). `Ctrl`, `Shift` and `Win` mean either side, and
`LCtrl`/`RCtrl`, `LShift`/`RShift` and `LWin`/`RWin` mean only that side;
`Alt` is left Alt only, and AltGr is never allowed. Every modifier not in the
chord, the other side of a one-sided modifier included, must stay up. **Record
keys** takes the modifiers you hold when you release the first one. It keeps
Ctrl's side and records Shift and Win as either side, so holding left Ctrl and
a Shift records the default. Saving applies it immediately, with no restart.
While command mode is enabled, Parla rejects a command hotkey inline, with a
warning, and does not save it, if:

- its modifiers equal, contain or sit inside the dictation hold's (for example
  `Ctrl+Alt` or `Ctrl+Alt+Shift` against `Ctrl+Alt+Space`), since pressing one
  would pass through the other, or
- it has a main key: **Ctrl+V stays reserved** for pasting.

With command mode off, the keyboard hook skips the command chord with one flag
check per key. The card still shows the warning, but saving never rejects a
command hotkey that is off, so it can't block a dictation rebind.

The **Draw hotkey** (Settings → **Draw mode** card, `draw_hotkey`) starts and
finishes a [Draw session](#draw-mode). It is an accelerator like the dictation
hotkey, modifiers plus one key, default **Win+Shift+D** (it avoids Ctrl+Alt, the
default dictation hold). Type it, or click **Record keys** and press it.
Pressing it never starts a dictation or command hold. Saving rebinds it at
once, with no restart. Save refuses it, with the reason under the field and
nothing saved, if:

- it is the dictation hotkey, or
- its modifiers include the dictation hold's (with `Ctrl+Alt+Space`,
  `Ctrl+Alt+D` would start a dictation before the D), or, while command mode
  is on, the command hotkey's (with `LCtrl+Shift`, `Ctrl+Shift+D`).

The check runs only when a save changes a hotkey, so a Draw hotkey that
clashes since an upgrade never blocks other saves; it just stays unbound
until you change it. A Draw hotkey that cannot be registered (an unsupported
key) is saved with a warning under the field; the previous one stays active
until Parla restarts, and from then on Draw mode has no hotkey until you fix it.

On Windows the hotkey is a keyboard-only low-level hook that ignores injected
input, except the dictation shortcut (see
[Macro keypads](#macro-keypads)); Tauri's global-shortcut plugin merely reserves the accelerator. If the
default is already taken at startup, Parla keeps running with a
disabled-hotkey tray tooltip so you can rebind it in Settings. `Ctrl+Alt+Space`
can also conflict with an IME or another global shortcut.

## History

Every completed dictation (success or failure) is appended as one JSON object per
line to **`%APPDATA%\com.matdac6.parla\history.jsonl`** on Windows
(`~/.local/share/com.matdac6.parla/history.jsonl` on Linux). The file is
append-only and written on a background thread after the paste, so it never
blocks dictation. A `kind` field (`"dictation"`, `"command"` or `"draw"`; `"benchmark"` on rows from
older versions, which are hidden) separates the kinds of row. Command rows (see
[Command mode](#command-mode-experimental)) and Draw rows (see
[Draw mode](#draw-mode)) are listed in the main window next
to dictations; the tray flyout shows dictations only.

The main window's **History** page is the place to read and copy transcripts;
its **Timings** page is the latency log. Each dictation's latency is split into
**Ready** (key-up to audio ready), **Transcribe** (audio ready to provider
returned), **Paste** (provider returned to input injection), and **Total**
(key-up to pasted). A dash means that stage never completed (a failed
transcription has no paste time). **Table view** on the Timings page lists
wall-clock time, provider, captured audio length, the four stages, the
transcript (full text on hover or click) and the error; failures are tinted.
Both pages update live, and **Clear history…** on the History page truncates
the file after a confirmation. Reads are bounded: the window requests the
newest 200 rows at a time and the backend walks the file backwards, so a large
history never has to fit in memory; corrupt lines are skipped.

## When something fails

A transcription failure (missing configuration, network, authentication,
timeout, empty audio, or an empty transcript) pastes nothing: Parla shows a
red cross in the pill, a short notification, and sets a red tray icon and error
tooltip. Recorder startup
failures notify too, but there is no clip to retry, so their pill has no
reload button. Clipboard and injection
failures also report an error; an injection failure can occur after input has
already reached the destination.

To recover, click the reload button on the failed pill, press **Retry** on the
failed entry in the app window, or choose **Retry last failed dictation** in the
tray after fixing the issue (the tray waits 300 ms for the menu to dismiss; the pill and window
buttons start immediately). Retry uses the current settings/provider and pastes
into whichever app has focus when injection runs. Busy retries report
"Busy, try again" and keep the clip; failed retries keep it as well.

The last failed clip is held in memory and saved as
**`%APPDATA%\com.matdac6.parla\clips\last-failed.wav`**. It survives restarts,
loads lazily on retry, and can be opened in an audio player. A new failure
replaces it; a successful retry deletes it. It contains your voice and stays
until replaced or successfully retried — delete it manually while Parla is
closed if you don't want it kept.

### The log file

Failures are appended, one timestamped line each, to
**`%APPDATA%\com.matdac6.parla\parla.log`** (local time, `2026-10-20 18:40:12 …`):
a failed dictation or command run, a settings save that failed or was refused,
Start with Windows and update errors, a failed history, stats or clipboard
write, a panic. It is the place to look after an autostart session, which has
no console. Stderr still prints everything it did.

The log never records a successful dictation, and nothing is written while you
dictate: a failure is written only after its notification is shown. The file
never writes a transcript itself (an error message from a service could still quote some text), and key-shaped strings (`sk-…`, `xai-…`) are redacted. At about 1 MB it is renamed to
`parla.log.1`, replacing the previous one, so the two files together stay under
about 2 MB. A message identical to the one just written is skipped for a
minute, so a failure that repeats every second (a missing microphone) does not
flood the file. Delete them freely; Parla recreates the log on the next failure.

Notification delivery on Windows is guaranteed only for installed apps with an
AppUserModelID; development may show PowerShell's name and icon, and delivery
from the unpackaged `parla.exe` is not guaranteed. The red tray icon and error
tooltip are always set as a fallback.

## Updates

Installed copies update themselves from the GitHub Releases of
`matdac12/parla`. About two minutes after start, and then at most once a day,
Parla reads `latest.json` from the newest release in the background. This
never touches the hotkey-to-paste path. When a newer version exists you get one
notification, an **Install / Later** banner at the top of the Parla window and a
dot on **Updates** in the sidebar. **Install** downloads the installer, checks
its signature against the public key built into Parla, closes Parla and
restarts it on the new version. The download may overlap a dictation; the
install does not. If a dictation or command run is in flight, Install shows
"Finishing your dictation…" and starts the installer once it has ended (it
gives up after two minutes with "Parla is still dictating", and you press
Install again). Every Install button goes through that one wait, and while the
installer takes over the hotkeys are ignored, like during a dictation.

**Settings → Updates** shows the version, **Check for updates now**, and the
**Update automatically** switch (the daily check; off means only the button
checks). The switch and the time of the last check live in
`%APPDATA%\com.matdac6.parla\updater.json`, not in `settings.json`.

Parla counts as installed when the installer's uninstall entry
(`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Parla`) names the
folder `parla.exe` runs from; with no entry it falls back to an `uninstall.exe`
beside the exe. A zip extracted straight into the installed folder is
therefore still "installed", and an update replaces that folder's files.

The portable zip cannot replace itself: it shows "new version available" and a
button to the release page. A build without the updater public key (see
`docs/development.md`, Releasing → Updates) has no checks and no notices.

## Resource use

Before windows were made lazy, measured once on a Windows 11 machine with the
app idle in the tray and OpenAI
as the active provider: about **610 MB** working set (**270 MB** private) in
total, of which `parla.exe` itself is only about 40 MB. Nearly all of the rest is
the WebView2 browser processes behind the four hidden windows of the time (main,
a separate history window since retired, benchmark, pill). With the local Parakeet model loaded, `parla.exe` grows by about
700 MB (about 1.4 GB working set in total). These are single measurements, not
benchmarks. The main window is now created on demand and
destroyed on close; the pill stays warm. The tray flyout (PARLA-60, measured
2026-10-17 on an i7-1370P at 150 % scaling, Parakeet loaded, 10 open/close
cycles) appears 122–162 ms after the click (median ~130 ms), adds one WebView2
renderer (about 55–75 MB private in total while open), and that renderer exits
when it closes. Afterwards about 6–12 MB stays in WebView2's shared GPU and
browser processes and does not grow with more opens; idle CPU and wakeups were
unchanged. The recorder drains audio every 10 ms
while recording and every 100 ms while idle, and start/stop commands wake it
immediately. After 60 s idle the microphone stream is paused and the recorder
stops polling: the open microphone was about 94 % of Parla's idle CPU, almost
all of it in Windows' `audiodg`. Model unloading is not implemented.

## Known limitations / untested on Windows

CI compiles and unit-tests on Linux and on the Windows runner. On a real Windows
machine the maintainer has so far confirmed: the app starts in the tray; OpenAI,
xAI and local Parakeet dictation paste into text fields; hold-to-talk, hands-free, Esc cancel and the recording pill
behave as described. Still unchecked: Windows Terminal, elevated windows,
lock/sleep recovery, notification delivery, clipboard restore under load, and
the failure/retry path.

- **No code signing.** Releases ship an unsigned installer and a portable zip,
  so Windows SmartScreen warns on first run. Signed behavior (including
  reliable notifications) is untested. Updates are signed with a separate
  updater key, which is not a Windows code-signing certificate.
- **Setup wizard and Start with Windows.** Built on Windows and unit-tested
  (the registry round trip runs on a throwaway key), but the first-run window
  and a real login start still need a hand check.
- **Elevated windows.** A non-elevated app cannot inject paste into
  elevated/admin windows (Windows UIPI). Secure desktop and applications that
  intercept Ctrl+V are unsupported. Windows Terminal must be allowed to paste
  with Ctrl+V.
- **Keyboard hook.** The hook is keyboard-only. A 100 ms watchdog (deferred
  during synthetic input) ends a hold or chord whose key-up was missed; the hook
  refreshes after recovery and every five seconds while idle to survive silent
  timeout removal. Hook permission, keyboard layouts, IME behavior, and
  lock/sleep recovery still need manual checks, and rebinding briefly pauses
  hotkey dispatch.
- **Esc.** Esc is swallowed only while recording, and a transcription already in
  flight cannot be cancelled.
- **Modifiers.** Paste reuses Ctrl if it is already held, and injected cleanup
  cannot change the physical modifier model: cleared Alt/Shift/Windows modifiers
  can appear released to other apps until pressed again. If you release Ctrl
  but keep Alt held when a hold ends, the paste can arrive as Ctrl+Alt+V.
- **Clipboard restore is best effort.** Restoration uses a timed delay, not an
  acknowledgement from the receiving app, so clipboard managers or slow consumers
  can cause stale or duplicate pastes. Only text is preserved (empty or non-text
  clipboards are not restored, and previous non-text formats are lost);
  comparing clipboard text does not detect copying identical text during the
  delay. A longer restore delay helps slow apps.
- **Local Parakeet.** The first run loads the whole model into RAM, costing more
  than later dictations; inference is CPU-only, so time grows with clip length
  (and it is weaker than the cloud providers on speech that switches between
  languages mid-sentence). Allow ~1.4 GB free while replacing the model.
- **Settings reload.** Settings are read at startup; editing `settings.json`
  externally requires a restart.
- **Memory.** The recording pill keeps WebView2 loaded; secondary windows release
  their resources on close. The older baseline is in
  [Resource use](#resource-use).
- **Linux.** Compiles and tests, but insertion is a no-op and Wayland is not a
  supported desktop.

## Recognition hints and latency

Settings includes an optional vocabulary editor (one term per line, at most 100
terms of 50 characters). The list belongs to the local user profile and ships
empty. Controls and angle brackets are rejected before requests; terms are
native recognition hints, with no transcript replacement or rewriting.
OpenAI `gpt-transcribe` and `gpt-live-transcribe` receive Italian and English
language hints and vocabulary keywords. Other OpenAI models retain only their
supported legacy language field. xAI receives repeated keyterms and otherwise
keeps automatic language detection; local Parakeet is unchanged.

Cloud setup starts during the initial 300 ms hold grace. Audio stays buffered
locally until the grace expires, and rejected holds or recording cancellation
close setup without uploading audio. The complete original recording is kept
for recovery; successful streaming skips full-clip batch conversion. Retry and
local transcription still receive the complete 16 kHz clip.

History records may include `stream_setup_ms` and `first_caption_ms`, measured
from streaming session start, unlike release-relative delivery stages. These
fields are absent in older records. Conversion savings are generally small;
provider/network finalization remains the main release-to-paste delay.
