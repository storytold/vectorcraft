# Hyphenation patterns

The twenty-three `hyph-*.tex` files are unmodified upstream files from
[hyphenation/tex-hyphen](https://github.com/hyphenation/tex-hyphen/tree/5684c0f51c0b81133db2efbe60a408b4155a3ff5/hyph-utf8/tex/generic/hyph-utf8/patterns/tex),
pinned at commit `5684c0f51c0b81133db2efbe60a408b4155a3ff5`.

## European languages

| File | Copyright | License |
|---|---|---|
| `hyph-fr.tex` | 1994-2002 Daniel Flipo, Bernard Gaulle, 2016 Arthur Reutenauer | MIT |
| `hyph-es.tex` | 1993, 1997 Javier Bezos, 2001-2019 Javier Bezos, CervanTeX | MIT |
| `hyph-nl.tex` | 1996 Piet Tutelaers | MIT |
| `hyph-da.tex` | 1994 Frank Jensen | MIT (the LPPL option is not selected) |
| `hyph-fi-x-school.tex` | 2020 Teemu Likonen, Arthur Rosendahl | MIT |
| `hyph-et.tex` | 2004-2015 Enn Saar | MIT (the LPPL option is not selected) |
| `hyph-lt.tex` | 1992 Sigitas Tolušis, Yannis Haralambous | MIT |
| `hyph-sk.tex` | 1992 Jana Chlebíková | MIT |
| `hyph-sl.tex` | 1990 Matjaž Vrečko | MIT (the LPPL option is not selected) |
| `hyph-el-monoton.tex` | 2008-2011 Dimitrios Filippou | MIT (the LPPL option is not selected) |
| `hyph-el-polyton.tex` | 2008-2011 Dimitrios Filippou | MIT (the LPPL option is not selected) |
| `hyph-uk.tex` | 1998-2001 Maksym Polyakov | MIT (the LPPL option is not selected) |

The Dutch, Finnish, Slovak, Greek and Ukrainian files name the MIT license
without its text, which is in the repository's `NOTICE`.

`src/hyphen/bundled.rs` reads them with craft-proof's pattern reader, the
exception words of `\hyphenation{…}` included. The fewest letters before and
after a break are the file's `hyphenmins` for typesetting: 2 and 3 in Estonian
and Slovak, 1 and 1 in Greek, 2 and 2 in the others. The Finnish and Lithuanian
files give none for typesetting and also take 2 and 2. A word with a letter its
language does not use stays whole. In
Dutch there is no break before a letter with a diaeresis, because Dutch spelling
drops the diaeresis there (`coördinatie`, `co-ordinatie`) and a break only adds
a hyphen. The Finnish patterns divide syllables as schools teach them and do not
know where the parts of a compound word meet. When the Greek text of a paragraph
has a letter with a breathing, a grave, a circumflex, an iota subscript, a breve or
a macron, composed or written with combining marks in any order, every Greek word of
the paragraph uses the polytonic patterns, one with only an acute included. In any
other paragraph Greek words use the monotonic ones. The two files divide some
consonants differently: `πάντων` breaks as `πάν-των` in the first kind of paragraph
and as `πά-ντων` in the second. The headers of the two files name the spelling each
is for (`el-polyton`, `el-monoton`). They give no way to tell the spelling of text
tagged only `el`; choosing it by paragraph is VectorCraft's own rule. In a word that
uses the polytonic patterns there is no break between an iota and the `η`, the `ω` or the `α` with a circumflex or a
breathing that it is written beside (`ἀρετῆι-σι`, `Ἅι-δης`). The polytonic file
has more characters than craft-proof's reader holds, so the matcher described
under Indian languages reads it. No pattern names a Greek letter with a breve or a
macron, so a word with one stays whole. In a Ukrainian word the apostrophe stays
with the letter before it (`бур'-ян`), in any of its characters `'`, `’` and `ʼ`.

The hyph-utf8 files of these languages in the Language menu are not bundled:

| Language | License in the file |
|---|---|
| Catalan, Swedish, Serbian: Latin | LPPL |
| Serbian: Cyrillic | LPPL or GPL, depending on the file |
| Czech | GPL |
| Croatian | LPPL, or a permission notice of its own |
| Norwegian | a permission notice of its own |

None of these licenses is on the
[allowlist](https://github.com/storytold/craft-contrib/blob/main/standards/licences.md).
The same is true of the general Finnish file, `hyph-fi.tex`.

Icelandic, Latvian, Hungarian and Romanian are also in the Language menu without
bundled patterns. A word in one of them breaks at the patterns of its installed
Language pack, and without one only where the Exceptions list marks it.

## Indian languages

Hindi, Marathi, Gujarati, Bengali, Punjabi (Gurmukhi), Tamil, Telugu, Kannada,
Malayalam, Odia and Assamese: copyright (C) 2016 Santhosh Thottingal.
VectorCraft uses these under their **MIT** license option; the full copyright
and permission notice is preserved at the top of each file. The alternative
LGPL/GPL licenses are not selected.

Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in
Devanagari, have no pattern file here. They break between orthographic syllables
(aksharas) by craft-proof's rules, which read no pattern file
(`src/hyphen/proof.rs`). The hyph-utf8 Sanskrit file's custom grant is outside
the repository's license allowlist, as is the LPPL license of CTAN's older
`sanhyph` package (#4947). Neither file is bundled. No language silently falls
back to Hindi or English rules; explicit user exceptions remain available.

The matcher (`src/hyphen/indic.rs`) reads only the contents of the TeX `\patterns{…}` block after
removing comments. Odd maximum weights permit breaks and even weights forbid
them (Liang patterns). Paragraph length limits count Unicode scalar values,
as for the existing English implementation. Automatic points and preferences
exceptions are restricted to whole Unicode graphemes and actual shaping
cluster starts. Both composers consume the same points; their existing
Hyphen Limit and Hyphenation Zone behavior applies.

Breaks after viramas are conservatively suppressed, including Tamil pulli
breaks permitted by the upstream patterns and Unicode grapheme segmentation.
This preserves consonant clusters even when the font subdivides them.
