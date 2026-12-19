# Browser speech

Manual **Play** remains available when the team speech mode is **Quiet**; Quiet suppresses automatic speech, not an explicit request.

A browser request that needs a published voice may initially find no system
voices and later receive them through `voiceschanged`. Each open admission
within the playback generation accepts one such notification. The callback
consumes that admission synchronously before deferring its continuation, so a
burst of duplicate notifications cannot restart one request. If the
continuation still finds no voices, it opens one fresh admission for a later
publication. If no publication yields voices within five seconds of the first
wait, the request fails and the queue advances. Stop, replacement, completion,
and page teardown invalidate every admission with the playback generation.

Browser utterance chunks retain the same ownership rule: each current chunk
can start its successor once. Intermediate ends never settle the queue entry;
the final end or an utterance error does. Stop and replacement invalidate
every retained callback before releasing the synthesis chain.

## Voice selection

`say.voices` is an ordered list of exact voice names scoped to an agent's
worktree. The first published name wins and stays selected for the page. If
none is published, playback refuses and names available voices.

Without names, Apple mobile browsers and speakers outside the roster use the
device default. Other browsers spread roster agents across the published
default's language, or the browser's language when there is no single marked
default. If there is no eligible voice for that language, the device default
speaks.

The default gets the first slot when the browser identifies it. For English,
the pool gives US, UK, and Australian voices one slot each before filling the
rest. A default from one of those regions already covers that slot. Then more
voices from those regions come before other English voices. Within a region,
premium, enhanced, and other local voices precede remote ones. ISO 639-1 and
ISO 639-3 compare equally: `en-US` and Firefox Android's `eng-US-f000` are
both US English. Firefox on Android reports locale profiles, not individual
speakers.

Teammates take distinct voices until the pool runs out. macOS novelty voices
never enter. If macOS publishes too few premium voices, a notice names the
reason and remedy once per page.
