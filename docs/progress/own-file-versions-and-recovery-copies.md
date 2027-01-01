# Own file versions keep their order, and recovery copies say whose they are

- When a person agrees in a save panel to replace the document's file, the automated save or export that
  opened the panel replaces the version that is there at the answer, also one of another program. This
  also holds when the options of the format or a question about something else follow. The OK of a question
  whether to replace files allows the version that is there at that moment in the same way.
- A version written after the answer stays when the last comparison, right before the file is replaced,
  finds it, also one that another program puts in the place of a link. What is written between that
  comparison and the replacement is written over.
- When File › Revert reads the file while a save is still written in the background, later writes compare
  the file with the version that came into it last: the one that was read, or the one that the save put
  there after that. The other one counts as another program's version when it is there again. The writes of
  the app count in the order in which they started, so a save that ends after a later copy or export over
  the file leaves the version of that one.
- The copies that a save cut short left of a file whose name is longer than 180 bytes start with the first
  part of that name and have letters that tell it from other names, so an open that fails names them too.
  The ones that earlier versions left for such a file do not say which file they are of, so they are not
  named. A short name that ends in such letters itself gets more of them, and an open that fails still names
  the copies that earlier versions left under that name alone.
- A `.tmp` file counts as unfinished only when the `.unfinished` file beside it names the same save.
  Another file that got the name of a moved `.unfinished` file marks nothing.
