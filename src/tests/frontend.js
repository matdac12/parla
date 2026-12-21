// Run with Vite at /tests/frontend.html. Uses the actual app DOM and modules;
// only desktop IPC/clipboard boundaries are replaced by Tauri's official mocks.
import { mockIPC } from "@tauri-apps/api/mocks";
import { emit as emitEvent } from "@tauri-apps/api/event";

const html = new DOMParser().parseFromString(await (await fetch("/app.html")).text(), "text/html");
document.body.replaceChildren(...html.body.childNodes);
const records = Array.from({ length: 2000 }, (_, i) => ({
  id: `saved-${i}`, kind: "dictation", started_at: Date.now() - i * 1000,
  provider_id: "openai", audio_ms: 2000, text: `Saved transcript ${i}`, error: null,
}));
let savedSettings;
let selectedProvider = "openai";
let rejectProviderSelection = false;
let holdHistory = false;
let finishHistory;
let autostart = { supported: true, enabled: false, stale: false, command: null, shortcut: null };
const ipcCalls = [];
let updateStatus = {
  enabled: true, current: "0.1.2", portable: false, auto: true, last_check: null,
  available: "0.1.3",
  dismissed: false, error: null,
};
async function emit(name, payload) {
  if (name === "dictation://recorded") records.unshift(payload);
  await emitEvent(name, payload);
}
mockIPC((command, args) => {
  ipcCalls.push({ command, args });
  switch (command) {
    case "get_settings": return {
      active_provider: "openai", hotkey: "Ctrl+Alt+Space", restore_delay_ms: 250,
      auto_send: false, safety_net: false, streaming_enabled: true, live_captions: true, local_model: "",
      dim_other_audio: false, dim_audio_level: 50,
      command: { enabled: false, hotkey: "LCtrl+Shift", model: "", reasoning_effort: "none", reminders: false },
      draw_hotkey: "Win+Shift+D",
      shot_copy_host: "",
      providers: {},
    };
    case "list_providers": return [{ id: "openai", display_name: "OpenAI", available: true, reason: null }, { id: "xai", display_name: "xAI Grok", available: true, reason: null }];
    case "select_provider": {
      if (rejectProviderSelection) throw new Error("disk full");
      selectedProvider = args.id;
      return null;
    }
    case "get_history": {
      const snapshot = records.slice(0, args.limit);
      return holdHistory ? new Promise((resolve) => { finishHistory = () => { holdHistory = false; resolve(snapshot); }; }) : snapshot;
    }
    case "has_failed_clip": return false;
    case "clear_history": records.length = 0; return null;
    case "check_command_hotkey": return null;
    case "get_stats": return { total_words: 100, dictations: 10, audio_ms: (4 * 60 + 12) * 60_000, first_used_at: Date.now() - 30 * 86_400_000, cost_usd: 0.84, unpriced_audio_ms: 0, unpriced_llm_tokens: 0 };
    case "update_status": case "check_for_update": return updateStatus;
    case "dismiss_update": return (updateStatus = { ...updateStatus, dismissed: true });
    case "set_auto_update": return (updateStatus = { ...updateStatus, auto: args.auto });
    case "save_settings":
      // save_with's Draw clash refusal, as hotkey.rs words it.
      if (args.settings.draw_hotkey === "Ctrl+Alt+D") throw "The Draw hotkey starts the dictation hotkey's hold";
      savedSettings = structuredClone(args.settings);
      return { warning: null };
    case "autostart_status": return structuredClone(autostart);
    case "set_autostart":
      if (args.enabled && autostart.shortcut) throw new Error("Parla.lnk in your Startup folder already starts Parla at login.");
      autostart = { ...autostart, enabled: args.enabled };
      return structuredClone(autostart);
    case "open_window": return null;
    default: throw new Error(`Unexpected IPC: ${command}`);
  }
}, { shouldMockEvents: true });
Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => {} } });
// The app renders in animation frames, and a minimized or background window
// never runs them, which would stall every render below. Probe once and, if
// frames are not coming, stand in a timer for them. Only timing changes.
if (!await new Promise((resolve) => { requestAnimationFrame(() => resolve(true)); setTimeout(() => resolve(false), 500); })) {
  window.requestAnimationFrame = (callback) => setTimeout(() => callback(performance.now()), 16);
}
const initialSettings = new URLSearchParams(location.search).has("settings");
location.hash = initialSettings ? "settings" : "home";
await import("../app.ts");
const settle = () => new Promise((resolve) => setTimeout(resolve, 100));
await settle();
// Wait for what a check asserts, not for a fixed time: the list renders in an
// animation frame, which is slow for 2000 rows and throttled in the background.
async function until(condition, message, timeout = 10_000) {
  const deadline = performance.now() + timeout;
  while (!condition()) {
    if (performance.now() > deadline) throw new Error(`Timed out waiting for: ${message}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}
// One animation frame, to let a render that must NOT happen have its chance.
const frame = () => new Promise((resolve) => requestAnimationFrame(() => resolve()));
window.frontendTestResults = [];
async function check(name, test) {
  try { await test(); window.frontendTestResults.push({ name, passed: true }); }
  catch (error) { window.frontendTestResults.push({ name, passed: false, error: String(error) }); }
}
function assert(value, message) { if (!value) throw new Error(message); }
// History rows sit in per-day lists inside #days; Home shows only the newest five.
const days = document.getElementById("days");
const rows = () => days.querySelectorAll("li");
const firstRow = () => days.querySelector("li");
const go = (page) => document.querySelector(`.nav [data-page="${page}"]`).click();
await check("initial tray Settings route opens the first settings page", () => {
  if (!initialSettings) return;
  assert(!document.getElementById("page-transcription").hidden, "Settings route was missed");
  assert(!document.getElementById("settings-form").hidden, "Settings form stayed hidden");
  assert(document.getElementById("page-home").hidden, "Home shown alongside Settings");
});
go("history");
await until(() => rows().length === 200, "History to render its first page");
await check("usage cards show audio time, cost and a projection after a week", async () => {
  const text = (id) => document.getElementById(id).textContent;
  assert(text("stat-words") === "100" && text("stat-dictations") === "10", "Counters missing");
  assert(text("stat-audio") === "4 h 12 m", `Audio time was ${text("stat-audio")}`);
  assert(text("stat-cost") === "$0.84", `Cost was ${text("stat-cost")}`);
  assert(document.getElementById("stat-cost-note").hidden, "Unpriced note shown with no unpriced audio");
  assert(text("stat-projected").includes("$10.22/yr"), `Projection was ${text("stat-projected")}`);
  assert(text("stat-projected").includes("$144"), "Wispr Flow comparison missing");
  await emit("stats://updated", { total_words: 3, dictations: 1, audio_ms: 42_000, first_used_at: Date.now() - 86_400_000, cost_usd: 0.002, unpriced_audio_ms: 90_000 });
  await settle();
  assert(text("stat-audio") === "42 s", `Short audio was ${text("stat-audio")}`);
  assert(text("stat-cost") === "< $0.01", `Tiny cost was ${text("stat-cost")}`);
  assert(!document.getElementById("stat-cost-note").hidden && text("stat-cost-note").includes("2 m"), "Unpriced note missing");
  assert(text("stat-projected").startsWith("yearly estimate from "), `Projection before a week of use was ${text("stat-projected")}`);
});
await check("new dictation preserves existing rows and Copy feedback", async () => {
  const existing = firstRow();
  const copy = existing.querySelector("button");
  copy.click();
  await settle();
  await emit("dictation://recorded", { ...records[0], id: "live-1", text: "New words" });
  await until(() => firstRow().textContent.includes("New words"), "new row to render");
  assert(days.contains(existing), "Existing row was rebuilt");
  assert(copy.textContent === "Copied", "Copy feedback was reset");
  assert(firstRow().textContent.includes("New words"), "New row missing");
  assert(rows().length === 200, "Page limit was not preserved");
});
await check("unchanged retry availability does not rebuild rows", async () => {
  const existing = firstRow();
  await emit("failure://changed", false);
  await settle();
  assert(firstRow() === existing, "Retry event rebuilt unchanged rows");
});
await check("hidden history defers DOM updates and catches up on return", async () => {
  const existing = firstRow();
  Object.defineProperty(document, "hidden", { configurable: true, value: true });
  document.dispatchEvent(new Event("visibilitychange"));
  await emit("dictation://recorded", { ...records[0], id: "live-hidden", text: "Received while hidden" });
  await settle();
  assert(firstRow() === existing, "Hidden window rendered an update");
  Object.defineProperty(document, "hidden", { configurable: true, value: false });
  document.dispatchEvent(new Event("visibilitychange"));
  await until(() => firstRow().textContent.includes("Received while hidden"), "deferred update to render");
});
await check("search keeps matching row identity and handles no matches", async () => {
  const existing = firstRow();
  const search = document.getElementById("search");
  search.value = "Received while";
  search.dispatchEvent(new Event("input"));
  await until(() => rows().length === 1, "search to narrow to one row");
  assert(firstRow() === existing, "Search rebuilt or lost its matching row");
  search.value = "no-such-transcript";
  search.dispatchEvent(new Event("input"));
  await until(() => rows().length === 0 && !document.getElementById("empty").hidden, "empty search state");
  search.value = "";
  search.dispatchEvent(new Event("input"));
  await until(() => rows().length === 200, "cleared search to restore the list");
});
await check("history stays deferred while browsing Settings", async () => {
  go("transcription");
  const existing = firstRow();
  await emit("dictation://recorded", { ...records[0], id: "live-settings", text: "During settings" });
  await frame();
  await frame();
  assert(firstRow() === existing, "History rendered while Settings was open");
  go("history");
  await until(() => firstRow().textContent.includes("During settings"), "History to show the update made during Settings");
});
await check("history reads do not overwrite dictations arriving during the read", async () => {
  holdHistory = true;
  document.getElementById("more").click();
  await emit("dictation://recorded", { ...records[0], id: "live-race", text: "Arrived during read" });
  finishHistory();
  await until(() => rows().length === 400, "expanded history page to render");
  assert(firstRow().textContent.includes("Arrived during read"), "History read overwrote the live dictation");
});
await check("a full 2000-row history only adds one DOM row per dictation", async () => {
  while (!document.getElementById("more").hidden) {
    const before = rows().length;
    document.getElementById("more").click();
    await until(() => rows().length > before, "next history page to render");
  }
  await until(() => rows().length === 2000, "full history page to render");
  assert(rows().length === 2000, "Full history page was not loaded");
  const retained = firstRow();
  let added = 0;
  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) for (const node of mutation.addedNodes) if (node.nodeName === "LI") added++;
  });
  observer.observe(days, { childList: true, subtree: true });
  await emit("dictation://recorded", { ...records[0], id: "live-full", text: "Newest in full history" });
  await until(() => firstRow().textContent.includes("Newest in full history"), "newest row to render");
  await frame();
  observer.disconnect();
  assert(added === 1 && days.contains(retained), `Expected one inserted row, got ${added}`);
  assert(rows().length === 2000, "Full list exceeded its cap");
});
await check("a Draw session row shows its text, Shot count and error", async () => {
  await emit("dictation://recorded", {
    ...records[0], id: "draw-1", kind: "draw", text: "this total is wrong\nmove the card right",
    shots: 2, audio_ms: 12_000, pasted: 400, error: "Point 3: request timed out",
  });
  await until(() => firstRow().textContent.includes("this total is wrong"), "Draw row to render");
  const meta = firstRow().querySelector(".mt").textContent;
  assert(meta.includes("Draw") && meta.includes("2 Shots") && meta.includes("12.0 s"), `Draw meta was ${meta}`);
  assert(meta.includes("Point 3: request timed out"), `Draw error missing from ${meta}`);
  assert(document.getElementById("history-lede").textContent.includes("1 Draw session"), "Lede does not count Draw sessions");
});
await check("provider choice saves immediately and preserves unrelated draft edits", async () => {
  go("transcription");
  const delay = document.getElementById("delay");
  delay.value = "350";
  delay.dispatchEvent(new Event("input"));
  document.querySelector('input[name="active_provider"][value="xai"]').click();
  await settle();
  assert(selectedProvider === "xai", "Provider choice was not persisted immediately");
  assert(!savedSettings, "Provider selection saved unrelated form edits");
  assert(delay.value === "350", "Provider selection discarded draft edits");
  rejectProviderSelection = true;
  document.querySelector('input[name="active_provider"][value="openai"]').click();
  await settle();
  assert(document.querySelector('input[name="active_provider"][value="xai"]').checked, "Failed provider save did not restore selection");
  assert(selectedProvider === "xai", "Failed provider save changed the active provider");
  rejectProviderSelection = false;
});
await check("clipboard preference saves without modifying language detection", async () => {
  go("clipboard");
  const checkbox = document.getElementById("auto-send");
  checkbox.checked = true;
  checkbox.dispatchEvent(new Event("change"));
  for (const id of ["streaming-enabled", "live-captions"]) {
    const control = document.getElementById(id);
    assert(control.checked, `${id} did not load its default`);
    control.checked = false;
    control.dispatchEvent(new Event("change"));
  }
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings?.auto_send === true, "Auto-send preference was not saved");
  assert(savedSettings.streaming_enabled === false && savedSettings.live_captions === false, "Live preferences were not saved independently");
  assert(!savedSettings.providers.openai?.language, "Language detection was changed");
});
await check("the SSH host for Shots saves trimmed, and is empty at first", async () => {
  go("dictation");
  const field = document.getElementById("shot-copy-host");
  assert(field.value === "", `SSH host loaded as ${field.value}`);
  field.value = " my-linux ";
  field.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings?.shot_copy_host === "my-linux", "SSH host was not saved");
});

await check("the Draw hotkey saves, and a refused one says why at the field", async () => {
  go("dictation");
  const field = document.getElementById("draw-hotkey");
  const warning = document.getElementById("draw-hotkey-warning");
  assert(field.value === "Win+Shift+D", `Draw hotkey loaded as ${field.value}`);
  field.value = "Win+Shift+E";
  field.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings?.draw_hotkey === "Win+Shift+E", "Draw hotkey was not saved");
  field.value = "Ctrl+Alt+D";
  field.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings.draw_hotkey === "Win+Shift+E", "A refused Draw hotkey was kept");
  assert(!warning.hidden && warning.textContent.includes("dictation hotkey's hold"), `Field warning was "${warning.textContent}"`);
  field.value = "Win+Shift+E";
  field.dispatchEvent(new Event("input"));
  assert(warning.hidden, "The warning outlived the edit that fixed it");
});
// Only this window clears history since the History window was retired
// (PARLA-59), so the check clears it here.
await check("clearing history removes every row and shows the empty state", async () => {
  go("history");
  await until(() => !document.getElementById("clear").disabled, "History to render before clearing");
  document.getElementById("clear").click();
  document.getElementById("confirm-clear").click();
  await until(() => rows().length === 0, "cleared history to empty the list");
  assert(records.length === 0, "History file was not cleared");
  assert(!document.getElementById("empty").hidden, "Cleared history empty state was not shown");
});
await check("vocabulary edits save and unsafe entries are rejected", async () => {
  go("vocabulary");
  const vocabulary = document.getElementById("vocabulary");
  assert(vocabulary.value === "", "Old settings should load empty hints");
  vocabulary.value = "Example product\nAPI";
  vocabulary.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings.vocabulary.join("|") === "Example product|API", "Vocabulary did not save");
  vocabulary.value = "<unsafe>";
  vocabulary.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings.vocabulary[0] === "Example product", "Unsafe vocabulary was submitted");
  assert(document.getElementById("status").classList.contains("status-error"), "Validation error missing");
  // Restore valid vocabulary before testing word replacements.
  vocabulary.value = "Example product";
  vocabulary.dispatchEvent(new Event("input"));
  document.getElementById("add-replacement").click();
  const row = document.querySelector("#replacements .replacement-row");
  const from = row.querySelector(".replacement-from");
  const to = row.querySelector(".replacement-to");
  from.value = "j galileo";
  from.dispatchEvent(new Event("input"));
  // Half-filled replacement must be rejected before IPC.
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(document.getElementById("status").classList.contains("status-error"), "Half-filled replacement should fail");
  to.value = "jGalileo";
  to.dispatchEvent(new Event("input"));
  document.getElementById("settings-form").requestSubmit();
  await settle();
  assert(savedSettings.replacements.length === 1 && savedSettings.replacements[0].to === "jGalileo", "Replacement did not save");
});
// Start with Windows (PARLA-52) and Run setup again (PARLA-100).
await check("Start with Windows applies at once and a Startup shortcut locks it", async () => {
  go("dictation");
  ipcCalls.length = 0;
  const box = document.getElementById("autostart");
  const note = document.getElementById("autostart-note");
  assert(!box.checked && !box.disabled, "The toggle did not load off and usable");
  box.checked = true;
  box.dispatchEvent(new Event("change"));
  await settle();
  assert(autostart.enabled && box.checked, "Turning it on did not reach set_autostart");
  assert(!ipcCalls.some((entry) => entry.command === "save_settings"), "Start with Windows went through Save");
  box.checked = false;
  box.dispatchEvent(new Event("change"));
  await settle();
  assert(!autostart.enabled, "Turning it off did not reach set_autostart");
  // Mattia's case: a Parla.lnk in the Startup folder. The page only re-reads on
  // focus once it has seen a shortcut, so a shortcut that appears while it is
  // open is found when turning the setting on is refused.
  autostart = { ...autostart, shortcut: "Parla.lnk" };
  box.checked = true;
  box.dispatchEvent(new Event("change"));
  await settle();
  assert(document.getElementById("autostart-result").textContent.includes("Parla.lnk"), "The refusal was not shown");
  assert(box.disabled && !box.checked, "A Startup shortcut did not lock the toggle");
  assert(note.textContent.includes("Parla.lnk"), "The note does not name the shortcut");
  assert(!document.getElementById("autostart-folder").hidden, "No Open Startup folder button");
  // Both set: the toggle stays usable so it can be turned off, with a warning.
  autostart = { ...autostart, enabled: true };
  window.dispatchEvent(new Event("focus"));
  await settle();
  assert(!box.disabled && box.checked && note.textContent.includes("both start Parla"), "Both-at-once was not reported");
  autostart = { ...autostart, enabled: false, shortcut: null };
});
await check("Run setup again opens the wizard", async () => {
  ipcCalls.length = 0;
  document.getElementById("run-setup").click();
  await settle();
  const call = ipcCalls.find((entry) => entry.command === "open_window");
  assert(call?.args.name === "setup", "Run setup again did not open the setup window");
});
await check("an available update shows a banner whose Later hides it, and the Updates page keeps Install", async () => {
  const banner = document.getElementById("update-banner");
  assert(!banner.hidden && banner.textContent.includes("0.1.3"), "Update banner missing");
  assert(!document.getElementById("update-dot").hidden, "Updates dot missing");
  document.getElementById("update-banner-later").click();
  await settle();
  assert(banner.hidden, "Later did not hide the banner");
  go("updates");
  await settle();
  assert(!document.getElementById("page-updates").hidden, "Updates page did not open");
  assert(document.getElementById("updates-version").textContent === "Parla 0.1.2", "Current version missing");
  assert(!document.getElementById("updates-act").hidden, "Install button hidden after Later");
  const auto = document.getElementById("updates-auto");
  auto.click();
  await settle();
  assert(updateStatus.auto === false && !auto.checked, "Update automatically did not turn off");
  await emit("update://waiting", null);
  await settle();
  assert(document.getElementById("updates-state").textContent === "Finishing your dictation…", "Install did not say it waits for the dictation");
  await emit("update://changed", { ...updateStatus, available: null, last_check: 1_700_000_000 });
  await settle();
  assert(document.getElementById("update-dot").hidden && document.getElementById("updates-act").hidden, "A cleared update stayed visible");
  await emit("update://changed", { ...updateStatus, enabled: false, available: null });
  await settle();
  assert(document.getElementById("updates-check").disabled && auto.disabled, "Controls stayed on without a public key");
});
const report = document.createElement("pre");
report.id = "test-results";
report.textContent = JSON.stringify(window.frontendTestResults, null, 2);
document.body.append(report);
window.frontendTestsDone = true;
