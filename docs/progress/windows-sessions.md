# Unsaved work at the end of a Windows session, and starts at the same moment

- When Windows signs the user out, restarts or shuts down, VectorCraft writes recovery copies of the unsaved changes, with valid SVG Source drafts applied, and closes, and the next start offers them. The wait for a copy that is still being written is limited to about two seconds. When that is not enough, or when a copy can't be written, the next start offers the last earlier copy, if there is one. Without unsaved changes it leaves no copies. A sign-out that is canceled changes nothing. When an installer asks the app to close, the copies are written in the same way and the app asks about the changes as usual when its window is closed.
- A plug-in that is changing the documents through commands at that moment is canceled, and the copies hold the documents as they were before it started.
- While Data Recovery is on, Setup… in the Print dialog on Windows writes recovery copies of the unsaved changes, without SVG Source drafts, before the printer driver's dialog opens, because the app can't write them while that dialog is open.
- An update that is ready to install is not started at the end of the session.
- Closing the window, Quit, Close All or Close a second time while the question about unsaved changes is open keeps the question, and Save, Don't Save and Cancel do what they say.
- Several starts at the same moment, such as several files opened together, open in one window.
- The first start of a portable copy does not copy the files that belong to an app running in the folder the settings come from.
