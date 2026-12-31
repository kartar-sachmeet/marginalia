// One agent reply as fixed pages for the reMarkable 2. The hub fills
// meta.json, prompt.md and reply.md beside this file and compiles it.
//
// The page is the tablet's screen size (1404 × 1872 px at 226 dpi), so a
// page fills the screen at 100%. The right margin is wide on purpose: it is
// where the owner writes feedback with the pen.

#import "@preview/cmarker:0.1.6"

#let meta = json("meta.json")
#let screen-width = 157.8mm
#let screen-height = 210.4mm
#let annotation-margin = 52mm
#let quiet = luma(110)

#set page(
  width: screen-width,
  height: screen-height,
  margin: (left: 14mm, right: annotation-margin, top: 16mm, bottom: 18mm),
  footer: context [
    #set text(size: 8pt, fill: quiet)
    // The tablet's own footer shows the page number.
    #meta.agent_label · #meta.name
  ],
)
#set text(size: 10pt, hyphenate: true)
#set par(justify: false, leading: 0.62em)
#show raw.where(block: true): block.with(fill: luma(240), inset: 6pt, radius: 2pt, width: 100%)
#show raw: set text(size: 8.5pt)
#show heading: set block(above: 1.1em, below: 0.6em)
#show heading.where(level: 1): set text(size: 13pt)
#show heading.where(level: 2): set text(size: 11.5pt)
#show heading.where(level: 3): set text(size: 10.5pt)
#show link: underline

// Header: who replied, where, and when.
#block(width: 100%, below: 10pt)[
  #text(size: 12pt, weight: "bold")[#meta.name]
  #linebreak()
  #text(size: 8.5pt, fill: quiet)[
    #meta.agent_label on #meta.machine · #meta.where · #meta.finished
  ]
]

// What was asked, so the reply reads on its own.
#if meta.has_prompt [
  #block(width: 100%, inset: (left: 8pt, y: 4pt), stroke: (left: 2pt + luma(170)), below: 12pt)[
    #set text(size: 8.5pt, fill: luma(60))
    #text(weight: "bold")[#meta.prompt_label]
    #cmarker.render(read("prompt.md"))
  ]
]

#cmarker.render(read("reply.md"))

// A reply taken from the agent's screen holds several turns: the owner's last
// prompt starts a page, and the tablet opens there.
#if meta.has_last_turn [
  #pagebreak(weak: true)
  #context [#metadata(here().page()) <last-prompt>]
  #cmarker.render(read("last-turn.md"))
]

#if meta.files.len() > 0 [
  #v(10pt)
  #line(length: 100%, stroke: 0.5pt + luma(170))
  #text(size: 9pt, weight: "bold")[Files changed]
  #set text(size: 8pt)
  #for file in meta.files [
    - #raw(file)
  ]
]

// A blank page for general feedback, sent with the pages written on.
#pagebreak()
#text(size: 12pt, weight: "bold")[Notes for #meta.name]
#linebreak()
#text(size: 8.5pt, fill: quiet)[Write here, then tap Send. Only pages with ink are sent.]
