# Unsaved work at the end of a Windows session, and starts at the same moment

- When Windows signs the user out, restarts or shuts down, VectorCraft writes recovery copies of the unsaved changes before Windows can stop it, and the next start offers them. Without unsaved changes it leaves no copies. A sign-out that is canceled changes nothing. When an installer asks the app to close, the copies are written and the app asks about the changes as usual when its window is closed.
- An update that is ready to install is not started at the end of the session.
- Closing the window, Quit, Close All or Close a second time while the question about unsaved changes is open keeps the question, and Save, Don't Save and Cancel do what they say.
- Several starts at the same moment, such as several files opened together, open in one window.
- The first start of a portable copy does not copy the files that belong to an app running in the folder the settings come from.
