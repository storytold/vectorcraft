# Unsaved work at the end of a Linux session

- When Linux or a BSD signs the user out, restarts or shuts down, VectorCraft writes recovery copies of the unsaved changes and closes without asking, and the next start offers them. Without unsaved changes it leaves no copies. The same happens when the terminal it was started from closes, with Ctrl+C in that terminal, and on Linux when the display server goes away.
- On a BSD, and on Linux where the X library has no `XSetIOErrorExitHandler`, an X server that goes away ends the app at once. The next start then offers the last periodic copies.
- When the recovery folder does not answer, for example because a copy is still being written there after about two seconds, the app can end without new copies. The next start then offers the last periodic ones.
- Ctrl+C a second time ends the app at once. An app started with `nohup` goes on when its terminal closes.
- An update that is ready to install is not started at the end of the session or when the display server goes away.
