# Opening window

Target: v0.4.0. Tracks #389.

## Why

Starting the viewer from the Start menu opens a large, mostly empty window
behind a 1.5 second splash. Given two paths, it loads everything before any
window appears, and on Windows a bad path looks like etchy not starting. The
first job is always the same: say which two sets to compare. The first window
should do that and nothing else.

## Goals

- A small window that asks for the old and new revision, usable by drop, browse,
  suggestion or a recent pair.
- A window on screen at once, whatever is loading behind it. Every load can be
  cancelled, and every failure is shown in the window.
- Never put a set on a side the user did not expect.

## Not goals

- No change to diff results, and no auto-align.
- No session files or named projects. Recent pairs are two paths, nothing more.
- No background work for the reload watcher; it keeps reloading as it does now.

## Approaches

- **A. One window that starts small and grows into the viewer (chosen).** One
  app state, and the same code on Windows, macOS, Linux and the web. The resize
  has to behave on each system.
- **B. A separate picker window, then a viewer window.** Closest to #389 as
  written, but two windows to keep in step, and the web can't do it.
- **C. Tidy the current welcome screen.** Least work, but still a big empty
  window.

## Behaviour

- No arguments: a 600 x 460 window with the logo, the version, an Old slot and a
  New slot. #389 asked for a splash; the small window replaces it.
- A drop goes to the highlighted slot: the first empty one, or the one last
  clicked. Two packs dropped together fill both slots.
- Pair order puts numbers in number order (`rev9` before `rev10`) and `old`
  before `new`. Swap fixes a wrong guess.
- Each set loads in the background as soon as it is picked, so a bad file shows
  its error before Compare. Compare (or Enter) diffs the two sets; filling both
  slots does not.
- With one side loaded, up to three neighbouring packs are offered for the other.
- Recent pairs load and compare in one click. A pair whose files are gone says
  which path is missing and stays in the list until removed.
- After Compare the window grows to 1100 x 760, or to the size the viewer last
  had.
- `etchy-gui <old> <new>` opens the full-size window at once and loads behind it.
- In the viewer, a load shows its progress with Cancel. A failed or cancelled
  load leaves the current comparison as it was.
- A single pack dropped on a full comparison asks whether it is Old or New.
- The Open menu has Swap and Recent.
- Web: the same card and rules, without window sizing, suggestions or recents.

## Left to the builder

Colours and spacing within the existing brand, the number of recent pairs kept,
how neighbours are ranked, and the wording of messages.
