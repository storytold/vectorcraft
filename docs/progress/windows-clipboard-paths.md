Windows Copy and Cut offer editable paths under the registered name `ADOBE AI3`
([Illustrator File Format Specification 7.0, §20](https://13thmonkey.org/documentation/fonts/AI7FileFormat.pdf#page=120)).
Copy uses the same registered format that [Paste](paste-freehand-clipboard.md) reads.
VectorCraft's existing legacy writer supplies a complete ASCII file. Straight segments,
Bézier handles, open and closed paths, compound paths, groups, solid fills and ordinary
strokes keep their point scale. Object names stay in the native copy.

The additional format is omitted for the whole selection when any object needs
unsupported paint, transparency, clipping, effects, text or images, or the selection
exceeds the geometry budget. Live compound shapes, Registration, process Lab and
spot names outside Windows-1252 also rule it out. A stroke that would lose an inner
lobe when trimming is enabled cannot be transferred as a plain stroke. The encoder
uses the trim setting at Copy time. The other clipboard formats and the paste order are
unchanged. The hidden legacy clipboard preferences still do not control conversion.
