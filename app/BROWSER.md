# Browser checks

## App checks use OMP's managed Chromium

Follow the repository's [managed-browser procedure](../AGENTS.md#browser-verification):
start `spice dev xtask -- app-demo`, wait for its endpoint, and open it with
OMP eval's `browser`. The demo's `sources` and `staged_generation` must identify
the current app build. Managed Chromium remains headless. For an intentional
theme matrix, call `await tab.emulate({ colorScheme })`; a stored
`spice:app-theme` preference still wins.

## Navigation

Exercise the canonical task, selection, scope, sub-view and graph-option
addresses defined by [Task overview](OVERVIEW.md#task-overview), plus Spice at
`#/spice`. Graph node budget stays local.

Click destinations and native card links: each adds one history entry; clicking
the current destination adds none. Scope chips, filter and graph adjustments
replace. Back, Forward, reload and a copied URL must restore the same complete
selection and options. Keep an unsent composition throughout navigation.
Close, Escape and backdrop unwind an owned panel sequence to its Chat opener.
In a fresh tab or manually entered panel address, they replace with Chat and
never leave the app. Card-link Back restores the previous panel; reopening
Spice makes the same lane link a fresh navigation and preserves focus arrival.

Inspect `history.state.spiceNavigation` after navigating, composing and opening
a Principals form. It must preserve other owners' fields and restore each
entry's Work row, panel offset, Chat top-card offsets, graph zoom/pan/budget,
Jobs selection/filter/query and focus key. Never store drafts, attachments,
requests, results, capability links, residency witnesses or Principals forms.
An unknown presentation version must not prevent URL navigation.

Exercise delayed rendering: restoration waits about 1.5 seconds, but a newer
arrival or reader scroll, pointer or key cancels it. Missing rows open nothing;
missing cards leave their plane unchanged; panel offsets clamp after the wait.
Jobs reopen only when the current resident generation and catalog still match.

Scrolling and focus write that presentation at most once a second, and only
when it changed. A link the reader follows records the departing place at
once. WebKit refuses more than 100 history writes in 30 seconds, so sustained
scrolling must never approach that budget. A refused presentation write is
dropped and the app keeps running. To check, count `replaceState` calls
during a long scroll.

Check at desktop and phone widths, including reduced motion. Pending detail
must hold its address; only settled absence removes missing selection roots,
with a notice, never widening the selection. A missing task opens Work; no
remaining roots or malformed addresses open Chat. Invalid sub-views return to
the task room. Authentication normalization replaces rather than pushes.

## Keyboard help

Run the [keyboard help checks](MENU.md#keyboard-help): they own the Escape,
`?`, double-Escape handoff, focus-return and layout cases for the help sheet.

## Team toolbar

With one through nine lanes at phone and desktop widths in LTR and RTL,
check the stagger, ring, halos at fleet edges, aligned strips and shared
48px cells. Confirm 32px buttons and 72px SEND. Read the ticker and open
arrangement from the lights by pointer and keyboard.

## Pass decisions

A Design whose completed pass offers outputs opens in its **Yours** row.
Check per-output Accept/Reject, optional output comments, bulk verdicts,
offered-output acceptance, the pass fact and tally, and the single
overall comment. Return requires non-whitespace text; the resolved-decision
button requires every verdict and names the result it will record.
Open the demo's **Revisit an earlier status output offer** to check the
return-only state and submit a return without activating its output.

Exercise actual decisions and returns on disposable app-demo passes at
1440px and 430px in Light and Dark. Verify the journal outcomes, including
individual verdicts and comments, rather than treating a socket reply as a
committed board transition. While sending, fields lock under a dashed notice
and the row stays put; a refusal retains the draft. At phone width the action
bar is fixed to the viewport bottom without horizontal overflow.

Keep process-based fixtures and wire-delay probes disposable. A moved native
witness can prove refusal retention without inventing a successful response.

## Design decision history

Open the concluded `DEMO-dPCb7200m` Design and activate **History**. Its permanent
demo decision `1` names its journal fact code, retains
the operator comments, and shows accepted output `DEMO-dPCb71zdX` as done at
integrated commit `a53ad58b1`; the completed output must never read as
unavailable merely because it left the open board. An output outside that
window resolves through the mounted Design's bounded detail queue, then shows
the same settled state. Check this view at 1440px and 430px in Light and Dark,
with no horizontal overflow or browser errors.
Decision cards in the room and History share this same fact-code and
output-state presentation.

## Design finish decisions

A Design whose completed pass offers no output opens it in its **Yours** row.
Check the pass fact, accepted decision comment, released output commit and
final-review evidence, Drafts finishing withdraws, and the
statement/workflow/claim witnesses. Activate **Finish: delivered** or
**Finish: premise failed** directly. Comments are optional except for
**Return to the room**. Reopen after finishing with and without a comment
and verify the recorded outcome. Exercise the same direct outcomes in the
Design observation composer, as well as separate **Close** and **Delete**
without comments. Cmd/Ctrl+Enter posts an observation, not a settlement.

The action bar and context disclosures are the complete GUI surface. They do
not render a terminal command or serialized decision; the native actions own
the prepared request.

Released output evidence does not widen the board's 20-row recent-finished
window. Every accepted output of the mounted Design enters the existing
bounded task-detail queue by exact identity; a board row supplies immediate
statement/status evidence while detail supplies its complete evidence. If the
identity is outside the board window, the evidence row reads as loading until
that answer lands, names a real read refusal and its diagnostic, and calls the
output missing only after `task::detail-unknown`.
Final-review wording follows the output workflow's positive clean settlement,
independently of the commit boundary: a Git-backed review fact, a finding, or a
pending clean review never reads as a clean final review. A completed clean
review must retain its fact, reviewer, status, and note without Git; an output
with no review must say so rather than imply success.

Exercise resolution and return as under [Pass decisions](#pass-decisions).

## Finished work disclosure

The closing Done group starts collapsed in a work scope. Selecting a finished
task directly, including a concluded Design's permalink, reveals its row once.
The Done button can then collapse and reopen that row; filtering or refreshing
the same selection must not override the operator's choice. A different direct
selection reveals its own row, while a new work scope starts collapsed.

Check completed tasks and concluded Designs at 1440px and 430px: initial reveal,
`aria-expanded=false` with no rendered finished rows after collapse, and the
same selected row and history after reopening. Returning to all work preserves
the scoped Done count rather than counting only the previously selected task.

Open a concluded Design's Permalink from an expanded Done row and a fresh
page: both must select its exact task address without an intermediate close.
Cover arrival from Work, Spice and startup before hydration, with normal and
reduced motion; dismissal returns focus to a surviving launcher.

## Mosaic card sizing

Prose cards fit their content and sit vertically centered in their allocated
lattice cells, capped at the cell height. Check the real message structure,
including its `.mosaic-message-content` clipping grid, prose, quotes and controls:
bare text in a card does not exercise the nested grid's intrinsic sizing.
Measurement cards keep natural height; boundary rows and image covers fill their
cells.

## Message action drawers

A message action rail reserves exactly one full-size opener. Closed, it is the
only control in flow and only its upper-left and lower-left corners are rounded;
Play, Copy and both Quote actions are clipped outside layout, pointer, and
focus participation. Opening slides the opener toward the left and reveals every
action as a square button between it and the stationary card edge. Closing
retracts the strip. The rail footprint and card box must not resize. Prose and
provider-failure cards, room publications, composer media, and rendered Markdown
images use this same structure.

At 1440px and 430px, compare the rail and card rectangles before and after
opening. Check that closed drawers expose only the full-size opener, every
action is usable when open, one-open-drawer exclusivity, Escape, keyboard focus,
Play, Copy from the first, middle and final hunks, both Quote destinations,
reduced motion, viewport clipping, and browser errors. Copied quoted lines keep
one `> ` per depth (`>` when blank), and a blank line ends each quote.

## Theme selector material

The Spice sidebar keeps Light, System, and Dark as three pressed buttons in one
theme group. Their selected face slides behind the semantic keyboard controls
and uses the transmitted, lit glass recipe of an active team slider thumb.
Its gradient, edge, and light catches remain legible without backdrop
filtering; reduced motion moves the presentation-only face without travel.

## Task graph workflow cues

Check the [Work standings](OVERVIEW.md#task-overview) and
[Design standing](DESIGNS.md#design-standing) on actual Mermaid overlays.
Each node has one frame, not a diagram stroke beneath a second overlay frame.
Passive and in-flight are solid, waiting is dotted, deleted is dashed, and
done has a quiet rounded tag. Verify waiting's containing-surface tone, the
pass-ready and awaiting-decision marks, and distinctions under reduced
contrast and forced colors; waiting must not borrow warning emphasis.

Check all four independent Prerequisites/Dependents combinations (no Both
button), and Drafts, Controllers and Settled separately and after URL reload.
A single-task address keeps its
own task visible. Filters preserve depth and list rows; lenses retain
truncation, retry, native pan/zoom/fit and keyboard overlays.
Activating a root focuses and opens its existing row. Activating an on-board
neighbor extends the URL's complete ordered selection, including roots hidden
by the filter, and opens the new row; an identity absent from the board stays
visible context.

## Browser branding

An authenticated tab leads with its project, for example `Atlas - 5 tasks`
or `Atlas - 1 design`. Its icon uses the project's initial, stable colour,
and tile pattern. The pattern can distinguish projects that share an initial
and colour without changing the work badge.
The `serve.project_name` setting in Git-common Spice config or its worktree
override wins at resident startup. Otherwise Spice uses the Git origin's
repository name, then root `package.json`, `pyproject.toml`, or `Cargo.toml`
package metadata, then the repository folder. No remote service is contacted.
The menu and the unauthenticated shell keep the `spice` brand.

The title and icon count open execution work, otherwise open Design work,
never both. The badge is green or plum respectively, with `99+` above 99;
the title keeps the exact count. A current empty board drops the badge.
The dot follows the shown rail's work mark, then the inbox. Reconnect keeps
the last count and marks it stale in amber; loading and disconnected have
distinct badges. Speech never retitles the tab.

## Image interaction

Exercise [image interaction](IMAGES.md) on real composer and retained-message
surfaces.

## Draft composer parity

The global composer is the inline-start overlay's strip under the header; its
operator launcher follows the [composer doctrine](OVERVIEW.md#drafts-and-oops-intake)
and opens or closes the human side. Check that the editor's DOM identity, typed
text and selection survive expansion, dismissal and conversion. Closed, the face shows
its whole rim and shadow on the bare header and the tabs hang alone, with
no strip surface, edge or clip; opening fades the glass in behind them, moving
neither face nor tab, and the sheet is cut off and out of the Tab order.
Choosing the operator launcher or a destination opens the sheet with the editor
focused and fades in the shared page veil. Open,
the sheet runs to the viewport's foot: editor, To row with Send/Create, then
Principals and the inbox scrolling on its own. On desktop, the composer stays
at inline-start and Spice at inline-end; both stand above exactly one veil,
with no additional darkening when the second sheet opens. Neither sheet masks
the other, both stay interactive, and closing either leaves the same veil
under the survivor; only closing the last removes it. A press inside either
keeps both, a press on the page beside them closes the composer, and Escape
closes the newest first. Opening the strip while Spice is open must work the
same. On a phone the closed strip shows the operator launcher and current
destination; with both overlays requested, Spice takes the screen and the
composer returns when it closes. In both themes and inline directions,
look for a bright hook in either gutter, an inner edge, doubled ring or seam. By
keyboard, each agent checkbox announces its name and state, Any is pressed
only with none chosen, chosen pills are solid accent among muted outlines, and
choosing never resizes a pill or the dialog. Several
chosen agents each get one card and one toast names every outcome; a refusal
keeps the composition with only refused agents chosen.
Verify that Any, a named send, and a broadcast to a fleet of one close the
sheet on durable acceptance and focus the exact recipient's Chat editor,
revealing its team if hidden. Back restores the previous route; a repeat on
that route refocuses without adding history. Keep the route while pending or
when the accepted lane is missing. A successful send to several closes in
place: typing a letter on the focused launcher reopens with that letter in
the draft; moving focus away leaves it closed.
An admitted send locks and dims the draft and marks the action busy without
relabeling. Escape and outside clicks close it; reopening shows the same
locked draft. Only durable acceptance clears or hands it off. Refusal or
transport failure keeps its fields and refocuses only an open editor. Check
that send, creation, save, and refusal use the shared toast without resizing
the composer or Draft editor.

Outside text fields, press `c` to open Chat; check Help lists the same key.
Press Command-Enter in Chat mode: one send goes to the chosen or best-matched
agent; in Task mode the first line alone creates nothing, and a blank line and
pitch paragraph create once. Press All with two or more agents, vacant
included, or hold Command-Shift in Chat with two or more occupied:
All presses and SEND compresses into the team's tinted FULL SEND; unchecking
one agent keeps the rest and, like releasing, restores SEND.
Press Command-Shift-Enter in Chat: the dialog goes pending, each occupied agent
gets one authored-body card, and acceptance clears and closes the composer.
Other modes leave composition and board unchanged.

Switch all four kinds with text, quotes and images present: the dialog,
editor, reserved action row, circular action and inbox rectangles must not
move or resize through any mode change, resizing or media addition. Only Chat
shows the To row's choices; work modes hide them without collapsing
it and change the textarea's title/pitch/context template, never adding a
Pitch, Topic or second context field. Quotes stay above the editor. Images use
the team composers' bounded, scrolling thumbnail strip over its lower inline
end, clearing writing space only while present; each thumbnail opens and
removes as in a team composer. Its attachment chooser is touch-only; desktop
adds images by paste or drop.

Compare the destination, DRAFT and HELP tabs with the hanging totals: only
each run's outside lower corners round, each tab owns its lower border, and no
strip-wide divider or accent rail crosses them. Check each kind's
[accent](OVERVIEW.md#drafts-and-oops-intake) in both themes; Draft is inert
in Chat.

Compare CREATE, SEND and FULL SEND with a team SEND: each is the same 72px
circle with the same edge, transmitted-glass face, catch, typography and press
material. Check that every label remains whole in both text directions.

Check the opening/closing fade against Spice: no moving edge or rewrapped
writing, immediate reduced-motion settlement, focus outside the closed strip,
and no Escape reopening during close. Empty/whitespace content
leaves Send/Create muted; applicable content lights the team SEND backlight
without a readiness rim. Hover/focus brighten it; pressing dims it. Held
Command adds the 2px command ring: Chat shares FULL's semantic blue while Task,
Plan and Design retain their kind accent; Chat's Command-Shift ring uses ink.

Send text, then an image alone: each arrives once and clears on acceptance.
Reload unsent text, quotes and an image; all survive. Create work with title,
pitch, description, quote and image; its unplaced task detail retains them.
Draft off stages then files after admission: the transient Draft row and a
submitted Draft left by phase-zero validation remain read-only, while a
transport refusal retains the local composition. Draft on records an editable
Draft and persists across dismissal. Creating the first editable Draft updates
the shared totals strip and `/work/drafts`; its width affects the editor only
below the composer's preferred width, without shifting Spice or its content
clearance. Check focus containment, image annotation and narrow-view overflow.

Exercise [Draft editing](OVERVIEW.md#drafts-and-oops-intake) through creation,
reopening after reload, and Save with an annotated image in every Kind.
Verify image artifacts and description in task detail, unchanged-media Save,
whole-set refusal before creation, and Command- or Control-Enter submission.
In the saved editor, change a field or the image set and try File Candidate
or Create without saving. The editor keeps the changes and asks for Save
Draft. The handoff works only after the saved revision is visible; filing a
controlled candidate does not activate it.

Every Quote control, on an agent message, a directive hunk, an image, or a
room post, has a Quote into the main composer companion. It adds the same
quote shard under the creator's key instead of the source's own composer,
opens the main composer in whichever mode it already holds, and focuses that
shard. The creator composes its shards exactly as a lane send does, so a
created Draft's description carries each quote link, with its reply, before the
text in shard order; task detail presents them as the resident resolved them,
and the Draft's editor resumes from the whole description. Check by quoting a
chat message in Task mode, creating it, and finding the quoted source in its
task detail.
Each quote arrival opens the creator only once. After changing its mode,
submission settlement must not replay that arrival: an accepted Message stays
in Message mode, refused Plan/Design work retains its mode and editor focus,
and successful work creation closes normally. A new quote arriving during
admission waits until settlement; it does not lose its one opening.

Exercise the shared [message-card](ROOMS.md#message-cards) and
[composer activity-rail](TRACE.md) contracts on real
transcript cards.
