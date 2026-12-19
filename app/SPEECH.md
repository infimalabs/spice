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

In the Spice sidebar under **Speech**, enter locales in your preferred order
(for example, `en-US, en-GB, en-AU`) and save. This browser uses the list for
new playback requests; leave it blank to restore automatic order. A locale is
a profile reported by the synthesizer, not a guarantee of accent or speaker.
Firefox on Android publishes locales and may use its own speaker for a locale.

`say.voices` is an ordered list of exact voice names scoped to an agent's
worktree. The first published name wins and stays selected for the page. If
none is published, playback refuses and names available voices.

Without names, Apple mobile browsers and speakers outside the roster use the
device default. Other browsers spread roster agents across the default
premium voice's language, otherwise the browser's language. ISO 639-1 and
ISO 639-3 compare equally, so `en-US` matches Firefox Android's `eng-US-f000`.
If there is no eligible voice for the chosen language, the device default speaks.

The pool fills in order: premium (`com.apple.voice.premium.` or ` (Premium)`),
enhanced (`com.apple.voice.enhanced.` or ` (Enhanced)`), other local, then
remote. macOS novelty voices never enter. Within a tier, preferred locales
rank first in the order entered; remaining voices follow by name. Teammates
take distinct voices until the pool runs out; agents on different teams may
share. The first time a Macintosh page needs a non-premium voice, a notice
names the reason and remedy.
