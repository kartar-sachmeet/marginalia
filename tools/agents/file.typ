// One file an agent's reply changed or mentioned, as pages for the reMarkable 2.
// The hub puts meta.json and the file (as content.<extension>) beside this
// template and compiles it. Same page and margins as reply.typ, so there is
// room to write on it and send the notes back to the agent.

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
    #meta.agent_label · #meta.name · #meta.title
  ],
)
#set text(size: 10pt, hyphenate: true)
#set par(justify: false, leading: 0.62em)
#show raw.where(block: true): block.with(fill: luma(240), inset: 6pt, radius: 2pt, width: 100%)
#show raw: set text(size: 8pt)
#show heading.where(level: 1): set text(size: 13pt)
#show heading.where(level: 2): set text(size: 11.5pt)
#show link: underline

#block(width: 100%, below: 10pt)[
  #text(size: 12pt, weight: "bold")[#meta.title]
  #linebreak()
  #text(size: 8.5pt, fill: quiet)[#meta.path · from #meta.name's reply · #meta.finished]
]

#if meta.kind == "markdown" {
  cmarker.render(read(meta.content))
} else if meta.kind == "image" {
  image(meta.content, width: 100%)
} else {
  raw(read(meta.content), lang: meta.lang, block: true)
}
