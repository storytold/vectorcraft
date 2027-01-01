# Own file versions keep their order, and recovery copies say whose they are

- When a person agrees in a save panel to replace the document's file, the automated save or export that
  opened the panel replaces the version that is there at the answer, also one of another program. This
  also holds when the options of the format or a question about something else follow. The OK of a question
  whether to replace files allows the version that is there at that moment in the same way. When no file is
  there at that moment, the export replaces none that comes later, also not one that the save panel allowed.
- A version written after the answer stays when the last comparison, right before the file is replaced,
  finds it, also one that another program puts in the place of a link. What is written between that
  comparison and the replacement is written over. An export over such a file in the place of a link leaves
  the version known of the document's own file as it is.
- When File › Revert reads the file while a save is still written in the background, later writes compare
  the file with the version that came into it last: the one that was read, or the one that the save put
  there after that. The other one counts as another program's version when it is there again. The writes of
  the app count in the order in which they started, so a save that ends after a later copy or export over
  the file leaves the version of that one. The end of a save decides nothing about the version of a copy or
  an export over the file that has started by then.
- When the answer of a save panel lets a save or an export go on, the window draws again without waiting for
  other input, so the message about a write that failed shows at once.
- The copies that a save cut short left of a file whose name is longer than 180 bytes start with the first
  part of that name in lower case and have letters that tell it from other names, so an open that fails names
  them too. The bytes are counted with each accent as a character of its own. Where the file system takes a
  name with its accents stored in their letters and one with the accents as characters of their own for one
  file, an open of either names the copies of both.
- The copies that earlier versions left of a file whose name has more than 180 bytes as it is stored do not
  say which file they are of, so they are not named. A short name that ends in such letters itself gets more
  of them, and an open that fails still names the copies that earlier versions left under that name alone.
- A `.tmp` file counts as unfinished only when the `.unfinished` file beside it names the same save.
  Another file that got the name of a moved `.unfinished` file marks nothing.
