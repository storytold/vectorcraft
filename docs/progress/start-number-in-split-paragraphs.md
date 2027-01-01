# Start number of a paragraph split between threaded frames

A number given with `text.setFormat {startNumber}` or taken away with `restartNumbering: false` now holds when the same call changes other paragraph attributes of a paragraph that goes on in a later frame of the thread. Before, the part in the later frame gave the paragraph its old number again when the story flowed. Making the paragraphs of a story numbered from 4 in one call numbers the first one 4, and the same call again changes nothing.
