# Parla

A Windows tray app that turns speech into text in whatever app has focus. It has three independent modes: dictation, command mode, and draw mode.

## Language

**Dictation**:
The mode where Parla pastes the raw transcript of what you said into the focused app, unchanged.
_Avoid_: transcription mode, normal mode

**Command mode**:
The separate mode where what you say is an instruction, and Parla shows an LLM's reply to it in the Card, or runs a tool. It is the only mode that uses an LLM.
_Avoid_: AI mode, rewrite mode, command dictation

**Command hotkey**:
The chord that starts command mode, separate from the dictation hotkey. By default it is left Ctrl plus either Shift.
_Avoid_: command shortcut, second hotkey

**Instruction**:
What you say in command mode, transcribed. It is sent to the LLM and is never pasted itself.
_Avoid_: prompt, command text

**Selection**:
The text selected in the focused app, read once the command hold is confirmed. With no selection, the instruction stands alone and Replace becomes Paste at the cursor.
_Avoid_: highlighted text, input text

**Pill**:
The small on-screen overlay that shows recording, transcribing and the result. Command mode uses an orange pill, so it never looks like dictation. Draw mode uses a red pill, which is also the session's control bar.
_Avoid_: bar, overlay, HUD

**Tool**:
An action from Parla's fixed allowlist that command mode's LLM may ask Parla to perform instead of replying with text, such as opening a URL.
_Avoid_: action, skill, plugin, function

**Command run**:
One use of command mode, from the confirmed hold to its outcome: a reply shown in the Card, a tool call, a failure or a cancel. Each run is recorded in history next to dictations, but is not counted as one.
_Avoid_: command dictation, LLM call, request

**Card**:
The floating panel above the pill that shows text Parla did not paste (a command mode reply, or a dictation caught by the Safety Net), or briefly confirms a Reminder the command created. It never takes focus.
_Avoid_: popup, toast, preview window, answer window, safety net window

**Safety Net**:
The rule that sends a dictation to the Card instead of pasting it when nothing editable has focus. It only acts on a confident "not editable"; when unsure, Parla pastes. Its setting (`safety_net`) also gates the editable probe that command replies use to pick the Card's buttons.
_Avoid_: fallback, editable check, focus guard

**To-do**:
An item in Mattia's Traccia Personal Space that he means to do, optionally on a Planned day. Command mode's reminder tool creates To-dos; it never creates Traccia Issues.
_Avoid_: task, issue, promemoria

**Reminder**:
A time of day on a To-do's Planned day when Traccia pings Mattia on Telegram. A To-do has at most one. Parla sets it but never delivers it.
_Avoid_: alarm, notification, due date

**Project reference**:
An `@KEY` in a To-do's title that names one of Mattia's Traccia Projects (for example `@CRM`). The LLM writes it from the Project list Parla puts in the request.
_Avoid_: tag, project link, mention

**Edit** and **Answer**:
The two kinds of command reply. An edit is text meant to go into the document (a rewrite, a translation, a drafted email), so the Card's main button is Replace or Paste. An answer is addressed to the user (an explanation, a calculation), so the main button is Copy. The LLM says which kind it wrote.
_Avoid_: rewrite vs question, action vs info

**Draw mode**:
The mode where you talk while marking things on screen, and Parla turns it into a list of Points to paste into an agent chat. Its transcript is raw, like dictation; it never uses an LLM.
_Avoid_: draw, screen recording mode, annotate mode

**Draw hotkey**:
The chord that starts and finishes a Draw session, separate from the dictation and command hotkeys.
_Avoid_: draw shortcut

**Draw session**:
One use of draw mode, from the Draw hotkey to the Draw hotkey again (finish) or the pill's cancel. Finishing puts its Points on the clipboard; Parla never pastes them. Each session is recorded in history but is not counted as a dictation.
_Avoid_: draw run, recording, capture session

**Mark**:
One freehand drawing on screen, from pressing the left mouse button with Shift held to letting go. Marks stay on screen until the next Next, then fade.
_Avoid_: annotation, stroke, drawing, circle

**Next**:
Shift plus right click (or the pill's Next button): it closes the current Point by taking its Shot and cutting the recording there. Finishing the session does an implicit Next if anything is pending.
_Avoid_: send, done, confirm

**Shot**:
The screenshot taken at Next of the app under the Marks, with every Mark drawn since the previous Next. Marks across two apps show both; with no Mark it is a plain screenshot of the app under the cursor. With no app there it shows the whole monitor. Parla's own windows never appear in it.
_Avoid_: screenshot, image, capture, snap

**Point**:
One piece of feedback in a Draw session: a Shot plus the words said since the previous Next. The session's output is its Points in order.
_Avoid_: item, feedback, step, note

**Shot marker**:
The `[Shot N: <path>]` that opens each Point's line in the pasted text, with the Shot's absolute path.
_Avoid_: image tag, placeholder, reference
