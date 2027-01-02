# Unsaved work at the end of a Linux session

- When Linux or a BSD signs the user out, restarts or shuts down, VectorCraft writes recovery copies of the unsaved changes and closes without asking, and the next start offers them. Without unsaved changes it leaves no copies. The same happens when the terminal it was started from closes, with Ctrl+C in that terminal, and when the display server goes away.
- Where the X library has no `XSetIOErrorExitHandler`, an X server that goes away ends the app at once. The next start then offers the last periodic copies.
- The app waits for the recovery folder for about two seconds in all. The document in front gets its copy first, then the others, the largest last. When the folder does not answer in that time, the next start offers the last periodic copies of the documents that got no new one.
- Ctrl+C a second time ends the app at once. An app started with `nohup` goes on when its terminal closes.
- An update that is ready to install is not started at the end of the session or when the display server goes away.
