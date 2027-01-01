# Agent inbox: read, annotate and answer coding agents from the tablet

Decided with the owner on 2026-12-15. This is the spec for the first version.

## What it does

An **Agents** folder in the Marginalia library holds one folder per coding
agent running in herdr on either PC (the main computer and a laptop). Each
finished reply from an agent becomes a page you can read, write on with the
pen, and send back. The agent continues from your handwritten feedback.

## Decisions

| Topic | Decision |
|---|---|
| What a reply is | The agent's latest finished reply, rendered as a readable page, with a list of the files it touched (openable read-only). |
| Agents covered | Every herdr/hc agent on both machines, each with its tool's icon. Clean reply adapters for **Claude Code, Codex, Antigravity and Grok Build** before shipping. Any other agent falls back to cleaned-up terminal text from `hc read`. |
| Subagents | hc subagents (terminals with a `parent`) are nested in the parent's folder under **Helpers**. The parent's badge includes unread helper replies. |
| History | Every reply is kept, newest first. |
| Layout | Fixed pages, never reflowed, so ink stays where it was written. **Wide margins** on every page for annotation (see Layout). |
| Feedback format | Pages with ink, plus an optional blank **Note** page at the end, sent as images with a short prompt. Unmarked pages are skipped. |
| Feedback routing | To the agent that wrote the reply. For a helper, its parent also gets a one-line note that the owner gave the helper feedback. |
| Busy agent | Feedback is queued and delivered when the agent's turn ends. The tablet shows "queued" until then. |
| Offline | Feedback waits on the tablet as "not sent yet" and goes out the next time it reaches the main computer. |
| Questions | Open `herdr-world ask` questions show at the top of the agent's folder: options as big buttons, free-form answers handwritten and sent as an image. Tool-permission prompts stay on the PC. |
| New tasks | v1 includes a **New task** page: write the task by hand, pick the main computer or the laptop, a space, a folder and the agent (Claude, Codex, Antigravity, Grok). Built as the **New agent** page: the hub writes `agents/launch.json` (machines, the agents installed on each, the Herdr app's spaces from `herdr-app ls`, and `Documents/Misc` and `Documents/Projects` to keep new work in: owner, 2026-12-31) every 5 minutes; Start puts a `launch` item in the outbox; agents start without permission prompts (owner, 2026-12-17: `claude`/`agy --dangerously-skip-permissions`, `codex --dangerously-bypass-approvals-and-sandbox`, `grok --always-approve`); the hub runs `hc run --bg --keep --no-parent --outlive-parent --label marginalia=task` there, with `herdr.space` and `herdr.tab` labels that make it a tab in the chosen space, and types the task (a picture of the handwriting) once the agent is idle. A start that fails is kept as `.undeliverable` and never retried, so one tap never starts two agents. |
| Agents at work | The card of an agent that is working says **Running** with three moving dots (owner, 2026-12-31), from `status` in its `agent.json`. Each step repaints one card's dots only, so e-ink doesn't flicker. |
| Ending agents | Holding a working agent's card offers **End agent**: an `end` item in the outbox names the agent's key; the hub checks the terminal still is that agent, runs `hc kill` and moves it to Archive. Retried until it works, e.g. while its machine is offline. Deleting an archived reply removes the tablet's copy; the hub keeps its own. |
| Alerts | Unread badge on the Agents folder and each agent folder, and a dot next to the clock in the status bar. No waking from sleep. |
| Ended agents | Marked "ended", moved to Archive after 7 days. Nothing is deleted automatically. |
| Network | The main computer is the hub. The tablet talks only to it, over USB or Wi-Fi. It reaches the laptop with hc over Tailscale SSH. Later (owner's request, 2026-12-15): a small Tailscale client on the tablet, if it doesn't slow it down, so it syncs from any Wi-Fi. |

## Layout

- Page margins: wide outer margin on the right for notes (about a third of the
  page width), generous top, bottom and left margins. Constants live in one
  place so they can be tuned after trying it.
- Header on each page: agent icon, agent name, machine, project, reply time and
  "reply N of M".
- Body: Markdown rendered with headings, lists and monospace code blocks;
  long code lines wrap with a marker instead of being cut off.
- Last page of a reply: touched files as tappable entries, then the Note page.

## As built (first iteration)

- `tools/agents/hub` (Python, run with `uv`): one `hc ls` lists every agent on
  both machines with status, turn and parent. When a turn ends it reads the
  replies with `tools/agents/replies.py`, which it pipes to the agent's machine
  through `hc exec -i` (nothing installed on the Mac). Claude Code is found from
  `~/.claude/sessions/<pid>.json`; Codex from its open rollout file, or (newer
  builds hide their files) the rollout that started when the process did.
  Antigravity and other agents fall back to their screen text for now.
- Each reply is typeset to a PDF with Typst (`tools/agents/reply.typ`): the
  tablet's page size, a 52 mm right margin for notes, the prompt quoted at the
  top, changed files at the end and a blank Notes page last. The tablet shows
  it in the existing PDF reader, so notes, lasso, AI, zoom and page turns all work.
- The tablet mirrors `<data>/agents` into an Agents folder (`src/library/agents.rs`):
  folders named after the agent with its tool's icon, helpers under Helpers,
  ended agents moved to Archive after a week, unread counts and a dot by the clock.
- Send (footer, left of the lasso) writes the reply's notes to `<data>/agents-outbox`.
  The hub pulls it, runs `marginalia --feedback-pages` on the computer to draw the
  inked pages exactly as the tablet does (`src/feedback.rs`), copies them beside the
  agent with `hc put` and prompts it with `hc send` straight away; a busy agent queues it (owner, 2026-12-16). Only an open dialog makes it wait.

- The hub keeps one SSH connection to the tablet open on its own thread (`TabletLink`).
  A small loop on the tablet reports notes in the outbox within 0.2 s, and new replies
  are pushed as soon as they are written; the hub then touches `agents/.arrived`, which
  is all the tablet watches. Without the cable the USB address is given up after 0.3 s
  instead of 3 s, and the cable is taken up again within 10 s of plugging it in.

- A reply opens at the owner's last prompt (owner, 2026-12-31), not at its end: page 1,
  where the prompt is quoted, or for a reply taken from the agent's screen the page its
  last prompt starts (`open_page` in the reply's JSON).

- Notes are named after the agent's own title, what it says it is working on (owner,
  2026-12-31); its hc name or herdr tab is only used until it has one. Archived replies
  keep the title they were written under (`agent_name` in the reply's JSON).

## Original architecture sketch

```
reMarkable (Marginalia)  <-- USB / Wi-Fi -->  computer: agent hub (daemon)
   Agents folder                                 |-- hc events / hc ls (local)
   reply pages + ink                             |-- hc on mid-dev-singh (Tailscale SSH)
   outbox (queued feedback)                      |-- per-agent reply adapters
                                                 '-- herdr-world ask (questions)
```

- **Hub (main computer, user systemd service).** Follows `hc events` on both machines.
  When an agent's turn ends, it reads the reply through that tool's adapter,
  renders it to fixed page images (same renderer as the tablet, so layout
  matches), and pushes it to the tablet. It pulls the tablet's outbox, copies
  feedback images to the agent's machine with `hc put`, and submits the prompt
  with `hc send` once `hc wait` says the agent is idle.
- **Adapters.** One per tool, each turning "terminal tN finished turn K" into
  reply Markdown plus touched files: Claude Code (`~/.claude/projects` JSONL),
  Codex (`~/.codex/sessions`), Antigravity (`~/.gemini/antigravity`, partly
  protobuf: the riskiest one), Grok Build (`~/.grok`). Fallback: `hc read`
  with prompts, spinners and tool chatter stripped.
- **Tablet.** New library section and a reply view built on the notebook view
  (fixed pages, ink, undo, lasso). Sync state is stored per reply: unread,
  read, annotated, queued, sent.
- **Identity.** Agents are keyed by machine + hc terminal id + session, so a
  restarted agent with the same pane keeps one folder only while the session
  is the same.

## Build order

1. Hub skeleton: follow `hc events` on both machines, list agents and helpers,
   detect finished turns.
2. Claude Code and Codex adapters; page renderer with the margin layout.
3. Tablet: Agents folder, reply view, badges, status-bar dot, sync over USB
   and Wi-Fi.
4. Feedback: inked pages + Note page, outbox, queue-until-idle, delivery with
   `hc put` / `hc send`, helper routing.
5. Antigravity and Grok Build adapters.
6. Questions from `herdr-world ask`; New task page; archive after 7 days.

## Open risks

- Antigravity stores conversations partly as protobuf; its adapter may need
  the terminal fallback until the format is understood.
- The tablet's Wi-Fi address changes; the hub has to find it (mDNS or a
  saved address that the tablet reports over USB).
- Handwriting in images depends on each agent's vision; agents without image
  input (if any) get a note that feedback is attached as files.
